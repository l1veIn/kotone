<script lang="ts">
  /*
   * “欢迎回到 Kotone 0.2.0”升级欢迎页（ADR 072“搬完告诉玩家” + 0.1.x 老用户升级体验）：
   * 升级后首次打开时盖在主窗口上（Settings.svelte 决定何时弹出），「关于」里可随时再看。
   * - 首屏极简：一眼说清「更新了大量新内容，但你之前用 Kotone 的方式完全没变」，列出本次搬过来的热键；
   * - 强推 DeepSeek Key：未配置琴音连接时高亮推荐一键填入 Key，连上后无缝进入老朋友升级引导；
   * - 完整迁移清单、备份路径与回滚说明默认折叠在下方「查看完整迁移清单」，不吓跑普通老用户，随时可展开。
   */
  import { onMount, tick, untrack } from "svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { toast, errText, settingsStore } from "../stores/ui";
  import { companionName } from "../stores/companion";
  import { asrStore } from "../stores/runtime";
  import { loadHearing, openExternal } from "../ipc";
  import { listAutomations, type Automation } from "../automation";
  import {
    dismissUpgradeNotes,
    getUpgradeNotes,
    groupByStep,
    openUpgradeBackup,
    openUpgradeHome,
    type UpgradeNote,
    type UpgradeNoteKind,
    type UpgradeNotes,
    type UpgradeStep,
  } from "../upgradeNotes";
  import stickerHello from "../../assets/brand/stickers/hello.webp";
  import { ArrowRight, CheckCircle2, ChevronDown, Download, FolderOpen, History, KeyRound, Mic, Sparkles } from "@lucide/svelte";

  const LEGACY_RELEASE_URL = "https://github.com/l1veIn/kotone/releases/tag/v0.1.14";

  let {
    initialSection = null,
    onClose,
    onOpenAutomation,
    onSetupKey,
    onCustomSetup,
    onOpenVoiceInput,
  }: {
    initialSection?: "rollback" | null;
    onClose: () => void;
    onOpenAutomation: (id?: string) => void;
    onSetupKey?: () => void;
    onCustomSetup?: () => void;
    onOpenVoiceInput?: () => void;
  } = $props();

  let data = $state<UpgradeNotes | null>(null);
  let renamed = $state<Automation[]>([]);
  let busy = $state(false);
  let startingAsr = $state(false);
  let loadError = $state<string | null>(null);
  let detailsOpen = $state(untrack(() => initialSection === "rollback"));
  let rollbackEl = $state<HTMLElement>();
  /** 两样都读过了（e2e 等它再断言哪一节没有） */
  let ready = $state(false);

  async function focusRollback() {
    detailsOpen = true;
    await tick();
    requestAnimationFrame(() => rollbackEl?.scrollIntoView({ behavior: "smooth", block: "start" }));
  }

  onMount(async () => {
    try {
      data = await getUpgradeNotes();
    } catch (e) {
      loadError = errText(e);
    }
    // 已按新名字改写的（玩家库里的；再存一次就不算了）
    renamed = await listAutomations()
      .then((all) => all.filter((a) => !a.instance && !!a.renamedIn))
      .catch(() => []);
    ready = true;
    if (initialSection === "rollback") {
      void focusRollback();
    }
  });

  const of = (kind: UpgradeNoteKind): UpgradeNote[] => (data?.notes ?? []).filter((n) => n.kind === kind);
  const carried = $derived(groupByStep(of("carried")));
  const reset = $derived(groupByStep(of("reset")));
  const changed = $derived(groupByStep(of("changed")));
  const errors = $derived(of("error"));
  const backups = $derived(of("backup"));
  /** 从本次搬迁记录里挑出与老用户热键直接相关的 1–3 条，首屏安心卡直接亮出（让他一眼认出自己的键）。 */
  const hotkeyHighlights = $derived(
    of("carried")
      .filter((n) => n.step === "instances" || n.step === "hotkeys")
      .slice(0, 3),
  );
  // 备份没做完：备份那一步记了出错（复制失败、改名失败），或者现在指着的是还没改名的 `.partial`
  const backupIncomplete = $derived(
    (data?.notes ?? []).some((n) => n.step === "backup" && n.kind === "error") || !!data?.backupDir?.endsWith(".partial"),
  );
  const hasCompanionConnection = $derived(Boolean($settingsStore?.assistant?.connectionId?.trim()));
  const localAsrNeedsStart = $derived($asrStore === "local-stopped" || $asrStore === "local-error");
  const name = $derived($companionName);

  const STEP_LABELS: Record<UpgradeStep, () => string> = {
    backup: m.system_upgrade_step_backup,
    settings: m.system_upgrade_step_settings,
    "game-library": m.system_upgrade_step_game_library,
    "companion-notes": m.system_upgrade_step_companion_notes,
    permissions: m.system_upgrade_step_permissions,
    automations: m.system_upgrade_step_automations,
    instances: m.system_upgrade_step_instances,
    hotkeys: m.system_upgrade_step_hotkeys,
    roles: m.system_upgrade_step_roles,
  };
  const stepLabel = (step: UpgradeStep | null) => (step ? STEP_LABELS[step]() : m.system_upgrade_step_other());

  async function openBackup() {
    try {
      await openUpgradeBackup();
    } catch (e) {
      toast(false, m.system_upgrade_backup_open_failed({ error: errText(e) }));
    }
  }

  async function openHome() {
    try {
      await openUpgradeHome();
    } catch (e) {
      toast(false, m.system_upgrade_home_open_failed({ error: errText(e) }));
    }
  }

  async function downloadLegacy() {
    try {
      await openExternal(LEGACY_RELEASE_URL);
    } catch (e) {
      toast(false, m.system_about_open_link_failed({ error: errText(e) }));
    }
  }

  async function startLocalAsr() {
    if (startingAsr) return;
    startingAsr = true;
    try {
      await loadHearing();
      toast(true, m.system_upgrade_local_asr_started());
    } catch (e) {
      toast(false, m.chat_local_asr_start_failed({ error: errText(e) }));
    } finally {
      startingAsr = false;
    }
  }

  async function dismissAndRun(after: () => void) {
    if (busy) return;
    busy = true;
    try {
      await dismissUpgradeNotes();
    } catch (e) {
      toast(false, m.system_upgrade_dismiss_failed({ error: errText(e) }));
    }
    busy = false;
    after();
  }

  function gotIt() {
    void dismissAndRun(onClose);
  }

  function setupKey() {
    void dismissAndRun(() => {
      if (onSetupKey) onSetupKey();
      else onClose();
    });
  }

  function customSetup() {
    void dismissAndRun(() => {
      if (onCustomSetup) onCustomSetup();
      else onClose();
    });
  }

  function openVoiceInput() {
    void dismissAndRun(() => {
      if (onOpenVoiceInput) onOpenVoiceInput();
      else onClose();
    });
  }

  function openAutomation(id?: string) {
    onClose();
    onOpenAutomation(id);
  }
</script>

{#snippet noted(groups: { step: UpgradeStep | null; notes: UpgradeNote[] }[], testid: string)}
  {#if groups.length > 0}
    <div class="mt-3" data-testid={testid}>
      <p class="m-0 text-xs font-semibold text-muted-foreground">{m.system_upgrade_noted()}</p>
      {#each groups as group (group.step ?? "")}
        <div class="mt-2" data-testid="upgrade-group" data-step={group.step ?? "other"}>
          <p class="m-0 text-xs font-semibold text-foreground/80">{stepLabel(group.step)}</p>
          <ul class="mt-1 mb-0 list-disc space-y-1 pl-5 text-[13px] leading-relaxed">
            {#each group.notes as note, i (i)}<li data-testid="upgrade-note">{note.what}</li>{/each}
          </ul>
        </div>
      {/each}
    </div>
  {/if}
{/snippet}

<div class="absolute inset-0 z-[60] flex items-center justify-center bg-black/50 p-5 backdrop-blur-sm" data-testid="upgrade-notes"
  data-ready={ready ? "true" : undefined}>
  <div class="relative flex max-h-full w-full max-w-xl flex-col overflow-hidden rounded-3xl border border-hairline bg-popover text-popover-foreground shadow-2xl"
    role="dialog" aria-modal="true" aria-labelledby="upgrade-notes-title">
    <div class="pointer-events-none absolute -top-20 left-1/2 h-40 w-80 -translate-x-1/2 rounded-full bg-kotone-violet/20 blur-3xl"></div>

    <div class="relative flex items-start gap-3.5 px-6 pt-6 pb-2">
      <img src={stickerHello} alt="" class="h-12 w-12 shrink-0" />
      <div class="min-w-0">
        <h2 id="upgrade-notes-title" class="m-0 text-lg font-bold">{m.system_upgrade_welcome_title()}</h2>
        <p class="mt-1 mb-0 text-[13px] leading-relaxed text-muted-foreground">{m.system_upgrade_welcome_subtitle()}</p>
      </div>
    </div>

    <div class="relative min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-3.5 text-[13px]">
      {#if loadError}
        <p class="m-0 rounded-xl border border-destructive/40 bg-destructive/8 p-3 text-destructive" data-testid="upgrade-load-error">
          {m.system_upgrade_load_failed({ error: loadError })}
        </p>
      {/if}
      {#if errors.length > 0}
        <section class="rounded-xl border border-destructive/40 bg-destructive/8 p-3" data-testid="upgrade-errors">
          <h3 class="m-0 text-sm font-semibold text-destructive">{m.system_upgrade_errors_title()}</h3>
          <p class="mt-1 mb-0 text-muted-foreground">{m.system_upgrade_errors_intro()}</p>
          <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 leading-relaxed">
            {#each errors as note, i (i)}
              <li data-testid="upgrade-error">
                {note.what}
                {#if note.error}<span class="block text-xs text-muted-foreground">{m.system_upgrade_error_reason({ error: note.error })}</span>{/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <!-- 安心卡：原来的用法完全没变 -->
      <section class="rounded-2xl border border-success/30 bg-success/6 p-4" data-testid="upgrade-reassurance">
        <div class="flex items-center gap-2 text-sm font-semibold text-success">
          <CheckCircle2 class="size-4 shrink-0" />
          <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_reassurance_title()}</h3>
        </div>
        {#if hotkeyHighlights.length > 0}
          <div class="mt-2.5 flex flex-wrap gap-1.5" data-testid="upgrade-hotkey-highlights">
            {#each hotkeyHighlights as item, i (i)}
              <span class="inline-flex items-center rounded-lg border border-success/30 bg-background/70 px-2.5 py-1 text-xs font-medium text-foreground">
                {item.what}
              </span>
            {/each}
          </div>
        {/if}
        <ul class="mt-2.5 mb-0 list-disc space-y-1 pl-5 text-[13px] leading-relaxed text-foreground/90">
          <li>{m.system_upgrade_reassurance_hotkey()}</li>
          <li>{m.system_upgrade_reassurance_data()}</li>
          <li>{m.system_upgrade_reassurance_where()}</li>
        </ul>
        <div class="mt-3 flex flex-wrap items-center gap-2">
          {#if localAsrNeedsStart}
            <button type="button" data-testid="upgrade-start-local-asr" disabled={startingAsr}
              class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-success/45 bg-success/15 px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-success/25 disabled:opacity-50"
              onclick={() => void startLocalAsr()}>
              <Mic class="size-3.5" />{startingAsr ? m.system_upgrade_starting_local_asr() : m.system_upgrade_start_local_asr()}
            </button>
          {/if}
          {#if onOpenVoiceInput}
            <button type="button" data-testid="upgrade-open-voice-input" disabled={busy}
              class="inline-flex h-7 items-center gap-1 rounded-lg border border-hairline bg-background/60 px-2.5 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:opacity-50"
              onclick={openVoiceInput}>
              {m.system_upgrade_open_voice_input()}
            </button>
          {/if}
          <button type="button" data-testid="upgrade-rollback-shortcut"
            class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-hairline bg-background/60 px-2.5 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            onclick={() => void focusRollback()}>
            <History class="size-3.5" />{m.system_upgrade_rollback_entry()}
          </button>
        </div>
      </section>

      <!-- 强烈推荐：填入 DeepSeek Key 开启 0.2.0 完整体验 -->
      {#if !hasCompanionConnection}
        <section class="rounded-2xl border border-primary/35 bg-primary/8 p-4" data-testid="upgrade-deepseek-cta">
          <div class="flex flex-wrap items-center gap-2">
            <span class="inline-flex items-center gap-1 rounded-full bg-primary/18 px-2 py-0.5 text-[11px] font-semibold text-primary">
              <Sparkles class="size-3" />{m.system_upgrade_cta_badge()}
            </span>
            <h3 class="m-0 text-sm font-semibold text-foreground">{m.system_upgrade_cta_title()}</h3>
          </div>
          <p class="mt-2 mb-0 text-xs leading-relaxed text-muted-foreground">{m.system_upgrade_cta_desc({ name })}</p>
          <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 text-[13px] leading-relaxed text-foreground/90">
            <li>{m.system_upgrade_cta_feat_companion()}</li>
            <li>{m.system_upgrade_cta_feat_wheel()}</li>
            <li>{m.system_upgrade_cta_feat_guide({ name })}</li>
          </ul>
          {#if onCustomSetup}
            <button
              type="button"
              data-testid="upgrade-custom-setup"
              disabled={busy}
              class="mt-2.5 text-xs text-primary/90 transition hover:text-primary hover:underline disabled:opacity-50"
              onclick={customSetup}
            >
              {m.system_upgrade_custom_setup()}
            </button>
          {/if}
        </section>
      {/if}

      <!-- 折叠：完整迁移清单、备份路径与回滚说明 -->
      <div class="rounded-2xl border border-hairline bg-card/45">
        <button
          type="button"
          data-testid="upgrade-details-toggle"
          aria-expanded={detailsOpen}
          class="flex w-full items-center justify-between gap-2 px-4 py-2.5 text-left text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
          onclick={() => (detailsOpen = !detailsOpen)}
        >
          <span>{detailsOpen ? m.system_upgrade_details_hide() : m.system_upgrade_details_show()}</span>
          <ChevronDown class="size-4 shrink-0 transition-transform {detailsOpen ? 'rotate-180' : ''}" />
        </button>

        {#if detailsOpen}
          <div class="space-y-5 border-t border-hairline px-4 py-4" data-testid="upgrade-details">
            <div>
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_title()}</h3>
              <p class="mt-1 mb-0 text-xs leading-relaxed text-muted-foreground">{m.system_upgrade_intro()}</p>
            </div>

            <section data-testid="upgrade-carried">
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_carried_title()}</h3>
              <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 leading-relaxed">
                <li>{m.system_upgrade_carried_keys()}</li>
                <li>{m.system_upgrade_carried_hotkeys()}</li>
                <li>{m.system_upgrade_carried_automations()}</li>
                <li>{m.system_upgrade_carried_chat_keys()}</li>
                <li>{m.system_upgrade_carried_data()}</li>
                <li>{m.system_upgrade_carried_music_login()}</li>
                <li>{m.system_upgrade_carried_mcp()}</li>
                <li>{m.system_upgrade_carried_also()}</li>
              </ul>
              {@render noted(carried, "upgrade-carried-noted")}
            </section>

            <section data-testid="upgrade-reset">
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_reset_title()}</h3>
              <p class="mt-1 mb-0 text-muted-foreground">{m.system_upgrade_reset_intro()}</p>
              <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 leading-relaxed">
                <li>{m.system_upgrade_reset_recap()}</li>
                <li>{m.system_upgrade_reset_plugin_switches()}</li>
                <li>{m.system_upgrade_reset_voice_input()}</li>
                <li>{m.system_upgrade_reset_plugin_settings()}</li>
                <li>{m.system_upgrade_reset_builtins()}</li>
                <li>{m.system_upgrade_reset_asr_hotkey()}</li>
                <li>{m.system_upgrade_reset_profile()}</li>
              </ul>
              {@render noted(reset, "upgrade-reset-noted")}
            </section>

            {#if changed.length > 0}
              <section data-testid="upgrade-changed">
                <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_changed_title()}</h3>
                <p class="mt-1 mb-0 text-muted-foreground">{m.system_upgrade_changed_intro()}</p>
                {@render noted(changed, "upgrade-changed-noted")}
              </section>
            {/if}

            {#if renamed.length > 0}
              <section data-testid="upgrade-renamed">
                <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_renamed_title()}</h3>
                <p class="mt-1 mb-0 text-muted-foreground">{m.system_upgrade_renamed_intro()}</p>
                <div class="mt-2 flex flex-wrap gap-2">
                  {#each renamed as automation (automation.id)}
                    <button type="button" data-testid="upgrade-renamed-automation"
                      class="rounded-lg bg-primary/12 px-3 py-1 text-xs font-semibold text-primary ring-1 ring-primary/35 transition-colors hover:bg-primary/20"
                      onclick={() => openAutomation(automation.id)}>{automation.name}</button>
                  {/each}
                </div>
              </section>
            {/if}

            <section data-testid="upgrade-backup">
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_backup_title()}</h3>
              {#if loadError}
                <p class="mt-1 mb-0 text-muted-foreground">{m.system_upgrade_load_failed({ error: loadError })}</p>
              {:else if data?.backupDir}
                <p class="mt-1 mb-0 text-muted-foreground" data-testid="upgrade-backup-intro">
                  {backupIncomplete ? m.system_upgrade_backup_dir_incomplete() : m.system_upgrade_backup_dir()}
                </p>
                <div class="mt-1.5 flex flex-wrap items-center gap-2">
                  <code class="min-w-0 break-all rounded-md bg-muted/70 px-2 py-1 text-xs" data-testid="upgrade-backup-dir">{data.backupDir}</code>
                  <button type="button" data-testid="upgrade-backup-open"
                    class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-hairline bg-background/50 px-2.5 text-xs transition-colors hover:bg-muted"
                    onclick={() => void openBackup()}>
                    <FolderOpen class="size-3.5" />{m.system_upgrade_backup_open()}
                  </button>
                </div>
              {:else if data}
                <p class="mt-1 mb-0 text-muted-foreground" data-testid="upgrade-backup-none">{m.system_upgrade_backup_none()}</p>
              {/if}
              {#if backups.length > 0}
                <p class="mt-2 mb-0 text-xs font-semibold text-muted-foreground">{m.system_upgrade_noted()}</p>
                <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 leading-relaxed">
                  {#each backups as note, i (i)}<li data-testid="upgrade-backup-note">{note.what}</li>{/each}
                </ul>
              {/if}
            </section>

            <section data-testid="upgrade-rollback" bind:this={rollbackEl} class="rounded-xl border border-hairline bg-background/40 p-3.5">
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_rollback_title()}</h3>
              <p class="mt-1 mb-0 leading-relaxed">{m.system_upgrade_rollback_intro()}</p>
              <div class="mt-2.5 flex flex-wrap items-center gap-2">
                <button type="button" data-testid="upgrade-rollback-download"
                  class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-primary/40 bg-primary/10 px-2.5 text-xs font-medium text-primary transition-colors hover:bg-primary/20"
                  onclick={() => void downloadLegacy()}>
                  <Download class="size-3.5" />{m.system_upgrade_rollback_download()}
                </button>
                <button type="button" data-testid="upgrade-rollback-open-home"
                  class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-hairline bg-background/60 px-2.5 text-xs transition-colors hover:bg-muted"
                  onclick={() => void openHome()}>
                  <FolderOpen class="size-3.5" />{m.system_upgrade_rollback_open_home()}
                </button>
                {#if data?.backupDir}
                  <button type="button" data-testid="upgrade-rollback-open-backup"
                    class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-hairline bg-background/60 px-2.5 text-xs transition-colors hover:bg-muted"
                    onclick={() => void openBackup()}>
                    <FolderOpen class="size-3.5" />{m.system_upgrade_backup_open()}
                  </button>
                {/if}
              </div>
              <ol class="mt-2.5 mb-0 list-decimal space-y-1 pl-5 leading-relaxed" data-testid="upgrade-rollback-steps">
                <li>{m.system_upgrade_rollback_step_quit()}</li>
                <li>{m.system_upgrade_rollback_step_install()}</li>
                <li>{data?.home ? m.system_upgrade_rollback_step_rename({ home: data.home }) : m.system_upgrade_rollback_step_rename_unknown()}</li>
                <li>{m.system_upgrade_rollback_step_copy()}</li>
                <li>{m.system_upgrade_rollback_step_models()}</li>
                <li>{m.system_upgrade_rollback_step_open()}</li>
              </ol>
              <p class="mt-2 mb-0 leading-relaxed text-muted-foreground">{m.system_upgrade_rollback_lost()}</p>
            </section>

            <section data-testid="upgrade-more">
              <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_more_title()}</h3>
              <ul class="mt-2 mb-0 list-disc space-y-1 pl-5 leading-relaxed">
                <li>{m.system_upgrade_more_welcome()}</li>
                <li>{m.system_upgrade_more_stop()}</li>
                <li>{m.system_upgrade_more_asr()}</li>
                <li>{m.system_upgrade_more_hotkeys({ name })}</li>
                <li>{m.system_upgrade_more_lua()}</li>
                <li>{m.system_upgrade_more_agent()}</li>
              </ul>
            </section>
          </div>
        {/if}
      </div>
    </div>

    <div class="relative flex flex-wrap items-center justify-between gap-2 border-t border-hairline px-6 py-4">
      {#if !hasCompanionConnection}
        <button data-testid="upgrade-notes-got-it"
          class="rounded-lg px-3 py-2 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground disabled:opacity-50"
          disabled={busy} onclick={gotIt}>
          {m.system_upgrade_keep_voice_only()}
        </button>
        <button data-testid="upgrade-notes-setup-key"
          class="inline-flex items-center gap-1.5 rounded-xl bg-primary px-4 py-2 text-xs font-semibold text-primary-foreground shadow-sm transition hover:brightness-110 active:scale-[0.98] disabled:opacity-50"
          disabled={busy} onclick={setupKey}>
          <KeyRound class="size-3.5" />
          {m.system_upgrade_cta_button()}
          <ArrowRight class="size-3.5" />
        </button>
      {:else}
        <span></span>
        <button data-testid="upgrade-notes-got-it"
          class="rounded-lg bg-primary px-4 py-2 text-xs font-semibold text-primary-foreground transition hover:brightness-110 active:scale-95 disabled:opacity-50"
          disabled={busy} onclick={gotIt}>
          {m.system_upgrade_got_it()}
        </button>
      {/if}
    </div>
  </div>
</div>
