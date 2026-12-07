<script lang="ts">
  // 「琴音 → 唤醒 → 语音唤醒」（ADR 017）：开关、唤醒模型下载、唤醒词、灵敏度、应答方式。
  // 设置在 config.json `assistant.wake`；状态与下载走 wake_status / wake_download_model。
  import { onMount } from "svelte";
  import { Download, LoaderCircle, Mic } from "@lucide/svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import { Input } from "$lib/components/ui/input";
  import {
    subscribeWake, subscribeWakeModel, wakeAcks, wakeChannelShareOptions, wakeDownloadModel,
    wakePhrases, wakeSensitivities, wakeStateText, wakeStatus,
    type ChannelShareOptions, type WakeModelProgress, type WakeStatus,
  } from "../../../../lib/wake";
  import { errText, patchSettings, settingsStore, toast } from "../../../../lib/stores/ui";
  import type { ChannelSharePermissionMode, ChannelShareWakeConfig, WakeConfig } from "../../../../lib/ipc";
  import { DEFAULT_ROLE, rolesList, type RoleInfo } from "../../../../lib/roles";
  import { DEFAULT_COMPANION_NAME, companionName } from "$lib/stores/companion";
  import { m } from "$lib/paraglide/messages.js";

  const defaultChannelShare: ChannelShareWakeConfig = {
    enabled: false,
    processes: [],
    mirrorOutputDevice: "",
    permissionMode: "full",
  };
  const wake = $derived<WakeConfig>($settingsStore?.assistant?.wake ?? {
    enabled: false, phrase: "qinyin-qinyin", sensitivity: "normal", ack: "voice", noSpeechTimeoutMs: 5000,
    channelShare: defaultChannelShare,
  });
  const channelShare = $derived<ChannelShareWakeConfig>({
    ...defaultChannelShare,
    ...(wake.channelShare ?? {}),
  });
  let status = $state<WakeStatus | null>(null);
  let channelOptions = $state<ChannelShareOptions | null>(null);
  let customProcess = $state("");
  let progress = $state<WakeModelProgress | null>(null);
  let downloading = $state(false);
  // i18n-ignore-start：唤醒词是玩家要说的话
  const phraseLabel = $derived(wakePhrases.find((p) => p.value === wake.phrase)?.label ?? "琴音琴音");
  // i18n-ignore-end
  // 唤醒词跟着角色走：只有没改过名字和唤醒词的琴音用这里的预置唤醒词，其他角色用自己在「角色」里设的。
  let role = $state<RoleInfo | null>(null);
  const roleKey = $derived(`${$settingsStore?.agent?.roleId ?? ""}|${$companionName}|${wake.phrase}`);
  $effect(() => {
    void roleKey;
    void rolesList().then((list) => { role = list.roles.find((r) => r.current) ?? null; }).catch(() => {});
  });
  const usesPreset = $derived(!role || (role.id === DEFAULT_ROLE && !role.wake.text.trim() && role.name === DEFAULT_COMPANION_NAME));
  const word = $derived(usesPreset || !role ? phraseLabel : role.wakeCheck.text);
  const percent = $derived(progress?.totalBytes ? Math.min(100, Math.round((progress.downloadedBytes / progress.totalBytes) * 100)) : null);

  onMount(() => {
    let disposed = false;
    const unlisten: (() => void)[] = [];
    void wakeStatus(wake.enabled).then((s) => { if (!disposed) status = s; }).catch(() => {});
    void wakeChannelShareOptions().then((opts) => { if (!disposed) channelOptions = opts; }).catch(() => {});
    void subscribeWake((s) => { status = s; }).then((u) => { if (disposed) u(); else unlisten.push(u); });
    void subscribeWakeModel((p) => { progress = p; }).then((u) => { if (disposed) u(); else unlisten.push(u); });
    return () => { disposed = true; unlisten.forEach((u) => u()); };
  });

  async function save(patch: Partial<WakeConfig>, message: string) {
    await patchSettings({ assistant: { wake: { ...wake, ...patch } } }, message);
    status = await wakeStatus({ ...wake, ...patch }.enabled).catch(() => status);
  }

  async function saveChannelShare(patch: Partial<ChannelShareWakeConfig>, message: string) {
    await save({ channelShare: { ...channelShare, ...patch } }, message);
  }

  function hasProcess(proc: string): boolean {
    const lower = proc.toLowerCase();
    return channelShare.processes.some((p) => p.toLowerCase() === lower);
  }

  async function toggleProcess(proc: string) {
    const lower = proc.toLowerCase();
    const next = hasProcess(proc)
      ? channelShare.processes.filter((p) => p.toLowerCase() !== lower)
      : [...channelShare.processes, proc];
    await saveChannelShare({ processes: next }, m.companion_channel_share_apps_saved());
  }

  async function addCustomProcess() {
    const trimmed = customProcess.trim();
    if (!trimmed) return;
    customProcess = "";
    if (hasProcess(trimmed)) return;
    await saveChannelShare(
      { processes: [...channelShare.processes, trimmed] },
      m.companion_channel_share_apps_saved(),
    );
  }

  const mirrorOptions = $derived.by(() => {
    const opts: { value: string; label: string }[] = [
      { value: "", label: m.companion_channel_share_mirror_auto() },
      { value: "none", label: m.companion_channel_share_mirror_none() },
    ];
    const seen = new Set(["", "none"]);
    for (const out of channelOptions?.outputs ?? []) {
      if (seen.has(out.name)) continue;
      seen.add(out.name);
      const suffix = out.isVirtualCable
        ? m.companion_channel_share_mirror_cable_suffix()
        : out.isDefault
          ? m.companion_channel_share_mirror_default_suffix()
          : "";
      opts.push({ value: out.name, label: `${out.name}${suffix}` });
    }
    if (channelShare.mirrorOutputDevice && !seen.has(channelShare.mirrorOutputDevice)) {
      opts.push({ value: channelShare.mirrorOutputDevice, label: channelShare.mirrorOutputDevice });
    }
    return opts;
  });

  const permissionOptions = [
    { value: "full", label: m.companion_channel_share_perm_full() },
    { value: "chat-only", label: m.companion_channel_share_perm_chat_only() },
  ];

  const customProcesses = $derived(
    channelShare.processes.filter(
      (p) => !(channelOptions?.presetApps ?? []).some((preset) => preset.process.toLowerCase() === p.toLowerCase()),
    ),
  );

  async function download() {
    if (downloading) return;
    downloading = true;
    progress = null;
    try {
      status = await wakeDownloadModel(wake.enabled);
      toast(true, m.companion_wake_model_downloaded());
    } catch (error) {
      toast(false, m.companion_wake_model_download_failed({ error: errText(error) }));
    } finally {
      downloading = false;
    }
  }
</script>

<SettingsSection title={m.companion_wake_title()} description={m.companion_wake_desc({ word, name: $companionName })} id="wake-settings">
  <div data-testid="wake-settings" class="contents">
    <SettingsRow label={m.companion_wake_enabled_label()} description={m.companion_wake_enabled_desc()}>
      {#snippet control()}
        <Switch data-testid="wake-enabled" bind:checked={() => wake.enabled, (checked) => void save({ enabled: checked }, checked ? m.companion_wake_enabled_on() : m.companion_wake_enabled_off())} aria-label={m.companion_wake_enabled_label()} />
      {/snippet}
      {#if status}
        <p class="m-0 flex items-center gap-1.5 text-xs {status.state === 'listening' ? 'text-success' : status.state === 'error' ? 'text-destructive' : 'text-muted-foreground'}" data-testid="wake-status" role="status">
          <Mic class="size-3.5 shrink-0" />{wakeStateText(status)}{status.state === "listening" && status.detections ? m.companion_wake_detections({ count: status.detections }) : ""}
        </p>
      {/if}
    </SettingsRow>
    {#if status && !status.modelReady}
      <SettingsRow label={m.companion_wake_model_label()} description={m.companion_wake_model_desc()}>
        {#snippet control()}
          <Button size="sm" variant="outline" data-testid="wake-download" disabled={downloading || status?.downloading} onclick={() => void download()}>
            {#if downloading || status?.downloading}<LoaderCircle class="size-3.5 animate-spin" />{percent !== null ? `${percent}%` : m.companion_wake_model_downloading()}{:else}<Download class="size-3.5" />{m.companion_wake_model_download()}{/if}
          </Button>
        {/snippet}
      </SettingsRow>
    {/if}
    {#if usesPreset}
      <SettingsRow label={m.companion_wake_phrase_label()} description={m.companion_wake_phrase_desc()}>
        {#snippet control()}
          <div class="w-44 max-w-full">
            <SelectField ariaLabel={m.companion_wake_phrase_label()} value={wake.phrase} options={[...wakePhrases]}
              onchange={(phrase) => void save({ phrase: phrase as WakeConfig["phrase"] }, m.companion_wake_phrase_saved({ phrase: String(wakePhrases.find((p) => p.value === phrase)?.label) }))} />
          </div>
        {/snippet}
      </SettingsRow>
    {:else}
      <SettingsRow label={m.companion_wake_phrase_label()} description={m.companion_wake_role_phrase_desc({ name: $companionName })}>
        {#snippet control()}
          <span class="text-sm font-medium" data-testid="wake-role-word">{word}</span>
        {/snippet}
      </SettingsRow>
    {/if}
    <SettingsRow label={m.companion_wake_sensitivity_label()} description={m.companion_wake_sensitivity_desc()}>
      {#snippet control()}
        <div class="w-44 max-w-full">
          <SelectField ariaLabel={m.companion_wake_sensitivity_aria()} value={wake.sensitivity} options={[...wakeSensitivities]}
            onchange={(sensitivity) => void save({ sensitivity: sensitivity as WakeConfig["sensitivity"] }, m.companion_wake_sensitivity_saved())} />
        </div>
      {/snippet}
    </SettingsRow>
    <SettingsRow label={m.companion_wake_ack_label()} description={m.companion_wake_ack_desc()}>
      {#snippet control()}
        <div class="w-44 max-w-full">
          <SelectField ariaLabel={m.companion_wake_ack_label()} value={wake.ack} options={[...wakeAcks]}
            onchange={(ack) => void save({ ack: ack as WakeConfig["ack"] }, m.companion_wake_ack_saved())} />
        </div>
      {/snippet}
    </SettingsRow>
  </div>
</SettingsSection>

<SettingsSection
  title={m.companion_channel_share_title()}
  description={m.companion_channel_share_desc({ word, name: $companionName })}
  id="channel-share-settings"
>
  <div data-testid="channel-share-settings" class="contents">
    <SettingsRow
      label={m.companion_channel_share_enabled_label()}
      description={m.companion_channel_share_enabled_desc()}
    >
      {#snippet control()}
        <Switch
          data-testid="channel-share-enabled"
          bind:checked={
            () => channelShare.enabled,
            (checked) =>
              void saveChannelShare(
                { enabled: checked },
                checked ? m.companion_channel_share_enabled_on() : m.companion_channel_share_enabled_off(),
              )
          }
          aria-label={m.companion_channel_share_enabled_label()}
        />
      {/snippet}
      {#if status}
        {@const cs = status.channelShare}
        <p
          class="m-0 text-xs {cs.error ? 'text-destructive' : cs.active ? 'text-success' : 'text-muted-foreground'}"
          data-testid="channel-share-status"
          role="status"
        >
          {#if cs.error}
            {cs.error}
          {:else if !channelShare.enabled}
            {m.companion_channel_share_status_off()}
          {:else if channelShare.processes.length === 0}
            {m.companion_channel_share_status_need_apps()}
          {:else if cs.active}
            {m.companion_channel_share_status_listening({ apps: cs.listeningProcesses.join(" / ") })}
          {:else}
            {m.companion_channel_share_status_waiting()}
          {/if}
        </p>
      {/if}
    </SettingsRow>

    {#if status}
      <SettingsRow
        label={m.companion_channel_share_prereqs_label()}
        description={m.companion_channel_share_prereqs_desc()}
      >
        <div class="flex flex-wrap gap-2 text-xs" data-testid="channel-share-prereqs">
          <span
            class="inline-flex items-center rounded-md border px-2 py-0.5 {status.modelReady ? 'border-success/40 text-success' : 'border-destructive/40 text-destructive'}"
          >
            {status.modelReady
              ? m.companion_channel_share_prereq_model_ok()
              : m.companion_channel_share_prereq_model_missing()}
          </span>
          <span
            class="inline-flex items-center rounded-md border px-2 py-0.5 {status.channelShare.mirrorDevice ? 'border-success/40 text-success' : 'border-border text-muted-foreground'}"
          >
            {status.channelShare.mirrorDevice
              ? m.companion_channel_share_prereq_mirror_ok({ device: status.channelShare.mirrorDevice })
              : m.companion_channel_share_prereq_mirror_none()}
          </span>
        </div>
      </SettingsRow>
    {/if}

    <SettingsRow
      label={m.companion_channel_share_apps_label()}
      description={m.companion_channel_share_apps_desc()}
    >
      <div class="flex flex-col gap-2" data-testid="channel-share-apps">
        <div class="flex flex-wrap gap-1.5">
          {#each channelOptions?.presetApps ?? [] as preset (preset.process)}
            {@const selected = hasProcess(preset.process)}
            <Button
              size="sm"
              variant={selected ? "default" : "outline"}
              class="h-7 px-2.5 text-xs"
              data-testid="channel-share-preset-{preset.process}"
              onclick={() => void toggleProcess(preset.process)}
            >
              <span>{preset.label}</span>
              {#if preset.running}
                <span class="ml-1 opacity-75">· {m.companion_channel_share_apps_running()}</span>
              {/if}
            </Button>
          {/each}
          {#each customProcesses as proc (proc)}
            <Button
              size="sm"
              variant="default"
              class="h-7 px-2.5 text-xs"
              aria-label={m.companion_channel_share_apps_remove({ app: proc })}
              onclick={() => void toggleProcess(proc)}
            >
              {proc} ×
            </Button>
          {/each}
        </div>
        <div class="flex max-w-sm items-center gap-2">
          <Input
            class="h-8 text-xs"
            bind:value={customProcess}
            placeholder={m.companion_channel_share_apps_placeholder()}
            onkeydown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void addCustomProcess();
              }
            }}
          />
          <Button
            size="sm"
            variant="outline"
            class="h-8 shrink-0 text-xs"
            disabled={!customProcess.trim()}
            onclick={() => void addCustomProcess()}
          >
            {m.companion_channel_share_apps_add()}
          </Button>
        </div>
      </div>
    </SettingsRow>

    <SettingsRow
      label={m.companion_channel_share_mirror_label()}
      description={m.companion_channel_share_mirror_desc()}
    >
      {#snippet control()}
        <div class="w-64 max-w-full">
          <SelectField
            ariaLabel={m.companion_channel_share_mirror_label()}
            value={channelShare.mirrorOutputDevice}
            options={mirrorOptions}
            onchange={(mirrorOutputDevice) =>
              void saveChannelShare({ mirrorOutputDevice }, m.companion_channel_share_mirror_saved())}
          />
        </div>
      {/snippet}
    </SettingsRow>

    <SettingsRow
      label={m.companion_channel_share_perm_label()}
      description={m.companion_channel_share_perm_desc({ name: $companionName })}
    >
      {#snippet control()}
        <div class="w-64 max-w-full">
          <SelectField
            ariaLabel={m.companion_channel_share_perm_label()}
            value={channelShare.permissionMode}
            options={permissionOptions}
            onchange={(permissionMode) =>
              void saveChannelShare(
                { permissionMode: permissionMode as ChannelSharePermissionMode },
                m.companion_channel_share_perm_saved(),
              )}
          />
        </div>
      {/snippet}
    </SettingsRow>
  </div>
</SettingsSection>
