<script lang="ts">
  // 角色页 → 权限：她做事时的几个习惯（执行中先接一句、对局复盘、思考强度、内容审核）。权限本身（模式、按工具的规则）挪到了
  // 「设置 → 权限」（ADR 059 第 3 期），这里只留一句和一个跳转。
  import { m } from "$lib/paraglide/messages.js";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import { Switch } from "$lib/components/ui/switch";
  import { patchSettings, settingsStore } from "../../../../lib/stores/ui";
  import { openTarget } from "../../../../lib/stores/navigation";

  const progressSpeech = $derived($settingsStore?.agent?.progressSpeech ?? true);
  const matchRecap = $derived($settingsStore?.agent?.matchRecap ?? true);
  const safetyCheck = $derived($settingsStore?.agent?.safetyCheck ?? true);
  const gameEffort = $derived($settingsStore?.agent?.gameEffort ?? "");
  const chatEffort = $derived($settingsStore?.agent?.chatEffort ?? "");
  const efforts = [
    { value: "default", label: m.companion_agent_effort_default_high() }, { value: "low", label: m.companion_agent_effort_low_faster() },
    { value: "high", label: m.companion_agent_effort_high() }, { value: "max", label: m.companion_agent_effort_max() },
    { value: "none", label: m.companion_agent_effort_none() },
  ];
  /** 游戏里（语音叫她）默认不思考（ADR 029：开着思考一句回答要多等十几秒）。 */
  const gameEfforts = [
    { value: "default", label: m.companion_agent_effort_default_none() }, { value: "low", label: m.companion_agent_effort_low() },
    { value: "high", label: m.companion_agent_effort_high() }, { value: "max", label: m.companion_agent_effort_max() },
    { value: "none", label: m.companion_agent_effort_none() },
  ];
</script>

<div class="space-y-6" data-testid="agent-settings">
  <SettingsSection title={m.companion_agent_section_title()} description={m.companion_agent_section_desc()}>
    <SettingsRow label={m.companion_agent_progress_speech_label()} description={m.companion_agent_progress_speech_desc()}>
      {#snippet control()}
        <Switch data-testid="agent-progress-speech" bind:checked={() => progressSpeech, (checked) => void patchSettings({ agent: { progressSpeech: checked } }, checked ? m.companion_agent_progress_speech_on() : m.companion_agent_progress_speech_off())} aria-label={m.companion_agent_progress_speech_label()} />
      {/snippet}
    </SettingsRow>
    <SettingsRow label={m.companion_agent_match_recap_label()} description={m.companion_agent_match_recap_desc()}>
      {#snippet control()}
        <Switch data-testid="agent-match-recap" bind:checked={() => matchRecap, (checked) => void patchSettings({ agent: { matchRecap: checked } }, checked ? m.companion_agent_match_recap_on() : m.companion_agent_match_recap_off())} aria-label={m.companion_agent_match_recap_label()} />
      {/snippet}
    </SettingsRow>
    <SettingsRow label={m.companion_agent_effort_label()} description={m.companion_agent_effort_desc()}>
      {#snippet control()}
        <div class="flex flex-wrap gap-2">
          <label class="flex items-center gap-1.5 text-xs text-muted-foreground">{m.companion_agent_effort_game()}
            <SelectField class="w-32" size="sm" ariaLabel={m.companion_agent_effort_game_aria()} value={gameEffort || "default"} options={gameEfforts}
              onchange={(v) => void patchSettings({ agent: { gameEffort: v === "default" ? "" : v } }, m.companion_agent_effort_game_saved())} /></label>
          <label class="flex items-center gap-1.5 text-xs text-muted-foreground">{m.companion_agent_effort_chat()}
            <SelectField class="w-28" size="sm" ariaLabel={m.companion_agent_effort_chat_aria()} value={chatEffort || "default"} options={efforts}
              onchange={(v) => void patchSettings({ agent: { chatEffort: v === "default" ? "" : v } }, m.companion_agent_effort_chat_saved())} /></label>
        </div>
      {/snippet}
    </SettingsRow>
    <SettingsRow label={m.companion_agent_safety_check_label()} description={m.companion_agent_safety_check_desc()}>
      {#snippet control()}
        <Switch data-testid="agent-safety-check" bind:checked={() => safetyCheck, (checked) => void patchSettings({ agent: { safetyCheck: checked } }, checked ? m.companion_agent_safety_check_on() : m.companion_agent_safety_check_off())} aria-label={m.companion_agent_safety_check_label()} />
      {/snippet}
    </SettingsRow>
    <!-- 权限挪到了「设置 → 权限」（ADR 059 第 3 期）：只留一句和一个跳转 -->
    <p class="my-3 text-xs text-muted-foreground" data-testid="agent-permissions-moved">
      {m.companion_agent_permissions_moved()}<button type="button" class="ml-1 font-medium text-primary hover:underline" data-testid="agent-open-permissions"
        onclick={() => openTarget({ page: "advanced", tab: "permissions" })}>{m.companion_agent_permissions_open()}</button>
    </p>
  </SettingsSection>

</div>
