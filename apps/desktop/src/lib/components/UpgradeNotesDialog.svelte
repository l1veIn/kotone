<script lang="ts">
  /*
   * “0.2.0 变了什么”（ADR 072“搬完告诉玩家”，第 4 步 10c）：升级以后第一次打开时盖在主窗口上（Settings.svelte 决定什么时候出来），
   * 「关于」里能再打开。每一节：
   * - 照搬了的 / 恢复了默认的：先是固定的一份名字（这次升级对谁都一样），再是这次逐条记下的（`kind` 是 carried / reset）；
   * - 别的变化（`changed`）、出错了（`error`，带原因）：只有记下了才有这一节；
   * - 逐条记下的按记下它的那一步分组（后端 `step`），`kind` 是后端写的时候就定好的，这里不猜；
   * - 备份在哪（路径 + 打开文件夹）、不能直接装回旧版本、已按新名字改写的自动化（点了去「自动化」页）、0.2.0 还有这些变化（固定的）。
   * “知道了”记下以后不再自动出来（`<KOTONE_HOME>/upgrade-notes-seen.json`）；没记下的照实说“下次打开还会出来”。读不到升级记录时
   * 照实说读不到（不说“没有找到备份”，装回旧版本那一步不带路径）。逐条记下的是后端写的中文原文，英文界面在标题里说一声。
   */
  import { onMount } from "svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { toast, errText } from "../stores/ui";
  import { companionName } from "../stores/companion";
  import { listAutomations, type Automation } from "../automation";
  import {
    dismissUpgradeNotes,
    getUpgradeNotes,
    groupByStep,
    openUpgradeBackup,
    type UpgradeNote,
    type UpgradeNoteKind,
    type UpgradeNotes,
    type UpgradeStep,
  } from "../upgradeNotes";
  import { FolderOpen } from "@lucide/svelte";

  let { onClose, onOpenAutomation }: { onClose: () => void; onOpenAutomation: () => void } = $props();

  let data = $state<UpgradeNotes | null>(null);
  let renamed = $state<Automation[]>([]);
  let busy = $state(false);
  let loadError = $state<string | null>(null);
  /** 两样都读过了（e2e 等它再断言哪一节没有） */
  let ready = $state(false);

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
  });

  const of = (kind: UpgradeNoteKind): UpgradeNote[] => (data?.notes ?? []).filter((n) => n.kind === kind);
  const carried = $derived(groupByStep(of("carried")));
  const reset = $derived(groupByStep(of("reset")));
  const changed = $derived(groupByStep(of("changed")));
  const errors = $derived(of("error"));
  const backups = $derived(of("backup"));
  // 备份没做完：备份那一步记了出错（复制失败、改名失败），或者现在指着的是还没改名的 `.partial`
  const backupIncomplete = $derived(
    (data?.notes ?? []).some((n) => n.step === "backup" && n.kind === "error") || !!data?.backupDir?.endsWith(".partial"),
  );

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

  async function gotIt() {
    if (busy) return;
    busy = true;
    try {
      await dismissUpgradeNotes();
    } catch (e) {
      toast(false, m.system_upgrade_dismiss_failed({ error: errText(e) }));
    }
    busy = false;
    onClose();
  }

  function openAutomation() {
    onClose();
    onOpenAutomation();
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

<div class="absolute inset-0 z-[60] flex items-center justify-center bg-black/50 p-6 backdrop-blur-sm" data-testid="upgrade-notes"
  data-ready={ready ? "true" : undefined}>
  <div class="flex max-h-full w-full max-w-2xl flex-col rounded-3xl border border-hairline bg-popover text-popover-foreground shadow-2xl"
    role="dialog" aria-modal="true" aria-labelledby="upgrade-notes-title">
    <div class="px-6 pt-6">
      <h2 id="upgrade-notes-title" class="m-0 text-base font-bold">{m.system_upgrade_title()}</h2>
      <p class="mt-1.5 mb-0 text-[13px] leading-relaxed text-muted-foreground">{m.system_upgrade_intro()}</p>
    </div>

    <div class="min-h-0 flex-1 space-y-5 overflow-y-auto px-6 py-4 text-[13px]">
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
                onclick={openAutomation}>{automation.name}</button>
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

      <section data-testid="upgrade-rollback">
        <h3 class="m-0 text-sm font-semibold">{m.system_upgrade_rollback_title()}</h3>
        <p class="mt-1 mb-0 leading-relaxed">{m.system_upgrade_rollback_intro()}</p>
        <ol class="mt-2 mb-0 list-decimal space-y-1 pl-5 leading-relaxed" data-testid="upgrade-rollback-steps">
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
          <li>{m.system_upgrade_more_hotkeys({ name: $companionName })}</li>
          <li>{m.system_upgrade_more_lua()}</li>
          <li>{m.system_upgrade_more_cs2()}</li>
          <li>{m.system_upgrade_more_agent()}</li>
        </ul>
      </section>
    </div>

    <div class="flex justify-end border-t border-hairline px-6 py-4">
      <button data-testid="upgrade-notes-got-it"
        class="rounded-lg bg-primary px-4 py-2 text-xs font-semibold text-primary-foreground transition hover:brightness-110 active:scale-95 disabled:opacity-50"
        disabled={busy} onclick={() => void gotIt()}>
        {m.system_upgrade_got_it()}
      </button>
    </div>
  </div>
</div>
