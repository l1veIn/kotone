<script lang="ts">
  /*
   * 「设置」（ADR 028）：一排分页，模型 · API 连接 · 声音 · 热键 · 调参 · 外观 · 系统 · 浏览器（原来的通用组）。
   * 原来的陪玩组（怎么叫她 · 她怎么回答 · 权限 · 用量）搬进了角色页，叫 唤醒 · 交互 · 权限 · 用量（交接第十一节第 8 条，2026-11-25）；
   * 只剩一组，就不再写组名。说明下面一行链接指过去，找老位置的人一眼看得到。
   * 判断标准照旧：“如果删掉角色，这项设置还需要吗？”需要的留在设置里。
   */
  import { tick } from "svelte";
  import { companionName } from "$lib/stores/companion";
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import AppearanceSettingsPanel from "$lib/appearance/AppearanceSettingsPanel.svelte";
  import ChatSection from "./advanced/ChatSection.svelte";
  import ConnectionsSection from "./advanced/ConnectionsSection.svelte";
  import ModelsSection from "./advanced/ModelsSection.svelte";
  import SoundSection from "./advanced/SoundSection.svelte";
  import HotkeysSection from "./advanced/HotkeysSection.svelte";
  import SystemSection from "./advanced/SystemSection.svelte";
  import TuningSection from "./advanced/TuningSection.svelte";
  import BrowserDataSettings from "./assistant/BrowserDataSettings.svelte";
  import PermissionsSection from "./advanced/PermissionsSection.svelte";
  import ConfigSearchDialog from "./advanced/ConfigSearchDialog.svelte";
  import { Search } from "@lucide/svelte";
  import { GENERAL_SECTIONS, type AdvancedSection } from "./advanced/types";
  import { m } from "$lib/paraglide/messages.js";

  let {
    section = "models",
    anchor,
    onSectionChange,
    onOpenOnboarding,
    onOpenCompanion,
  }: {
    section?: AdvancedSection;
    /** 打开后滚到某个分组（聊天里的“去看看”）。 */
    anchor?: { id: string; n: number } | null;
    onSectionChange?: (next: AdvancedSection) => void;
    onOpenOnboarding: () => void;
    /** 角色页的唤醒（原「设置 → 怎么叫她」）。 */
    onOpenCompanion?: () => void;
  } = $props();

  const name = $derived($companionName);
  /** 查找设置（ADR 073 第 3 期，只读）。 */
  let searching = $state(false);

  $effect(() => {
    const target = anchor;
    if (!target) return;
    void tick().then(() => requestAnimationFrame(() =>
      document.getElementById(target.id.startsWith("models-") ? "models-category" : target.id)?.scrollIntoView({ block: "start" })));
  });
</script>

<SettingsPage title={m.system_advanced_title()} description={m.system_advanced_description({ name })} testid="advanced-page">
  <div class="-mt-3 flex flex-col gap-3">
    {#if onOpenCompanion}
      <!-- 原来陪玩那一排搬走了：指一下新位置 -->
      <p class="m-0 text-xs text-muted-foreground" data-testid="advanced-companion-moved">
        {m.system_advanced_companion_moved({ name })}<button type="button" class="ml-1 font-medium text-primary hover:underline" data-testid="advanced-open-companion"
          onclick={onOpenCompanion}>{m.system_advanced_companion_open({ name })}</button>
      </p>
    {/if}
    <div class="flex flex-wrap items-center gap-2">
    <nav class="flex w-fit max-w-full flex-wrap gap-0.5 rounded-xl bg-muted/70 p-1" aria-label={m.system_advanced_nav_label()} data-testid="advanced-nav">
      {#each GENERAL_SECTIONS as tab (tab.id)}
        {@const active = section === tab.id}
        <button
          type="button"
          data-testid={`advanced-nav-${tab.id}`}
          aria-current={active ? "page" : undefined}
          class="h-7 rounded-lg px-3 text-xs font-medium transition-colors
            {active ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => onSectionChange?.(tab.id)}
        >
          {tab.label}
        </button>
      {/each}
    </nav>
    <!-- 查找设置：分页那一排右边一个小按钮，点开是只读的查找框（待玩家定） -->
    <button type="button" class="ml-auto flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-xs text-muted-foreground hover:bg-muted/60 hover:text-foreground"
      data-testid="config-search-button" onclick={() => (searching = true)}>
      <Search class="size-3.5" aria-hidden="true" />{m.system_config_search_button()}
    </button>
    </div>
  </div>
  <ConfigSearchDialog bind:open={searching} />

  <div>
    <!-- 模型清单会校验已下载 ONNX，保持挂载避免切 tab 重复哈希；其它页按需创建 -->
    <div class:hidden={section !== "models"}>
      <ModelsSection focus={anchor?.id.startsWith("models-") ? { category: anchor.id.slice(7), n: anchor.n } : null} />
    </div>
    {#if section === "connections"}
      <ConnectionsSection />
    {:else if section === "sound"}
      <SoundSection />
    {:else if section === "hotkeys"}
      <!-- 全部热键（ADR 040 D2、D3）：只在这里改；别的页面的“去改”带着行 id 过来（anchor = hotkey-<id>），
           唤醒页的“去加”打开“加一个”（anchor = hotkeys-add-<种类>，第 3 期） -->
      <HotkeysSection focus={anchor?.id.startsWith("hotkey-") || anchor?.id.startsWith("hotkeys-add") ? anchor.id : null} />
    {:else if section === "permissions"}
      <!-- 权限只有一张表（ADR 059 第 3 期）：谁在调用 × 做什么 -->
      <PermissionsSection />
    {:else if section === "tuning"}
      <TuningSection />
    {:else if section === "system"}
      <SystemSection {onOpenOnboarding} />
    {:else if section === "browser"}
      <!-- 内置浏览器（ADR 031；开关放在设置里，ADR 038）：开关、清除登录、扩展 -->
      <div class="space-y-6" data-testid="settings-browser"><BrowserDataSettings /></div>
    {:else if section === "appearance"}
      <!-- 外观：配色、明暗、缩放、字体（只影响设置窗口，偏好存在本机；ADR 023 从「通用」搬来） -->
      <SettingsSection title={m.system_section_appearance()} description={m.system_advanced_appearance_description()} id="appearance-title">
        <AppearanceSettingsPanel />
      </SettingsSection>
    {:else if section === "chat"}
      <ChatSection />
    {/if}
  </div>
</SettingsPage>
