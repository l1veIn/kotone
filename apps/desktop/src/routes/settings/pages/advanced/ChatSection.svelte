<script lang="ts">
  // 「设置 → 聊天」：整合主窗口聊天流的轻流水收纳（output.chatStreamFold）与游戏内悬浮窗设置（BubbleSettings）。
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import type { ChatStreamFold } from "../../../../lib/ipc";
  import { patchSettings, settingsStore } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import BubbleSettings from "../assistant/BubbleSettings.svelte";

  const foldMode = $derived<ChatStreamFold>($settingsStore?.output?.chatStreamFold ?? "live");

  const foldOptions: { value: ChatStreamFold; label: string }[] = [
    { value: "live", label: m.system_chat_stream_fold_live() },
    { value: "after_turn", label: m.system_chat_stream_fold_after_turn() },
    { value: "expand", label: m.system_chat_stream_fold_expand() },
    { value: "hide", label: m.system_chat_stream_fold_hide() },
  ];

  const foldHints: Record<ChatStreamFold, () => string> = {
    live: m.system_chat_stream_fold_live_hint,
    after_turn: m.system_chat_stream_fold_after_turn_hint,
    expand: m.system_chat_stream_fold_expand_hint,
    hide: m.system_chat_stream_fold_hide_hint,
  };

  async function saveFold(next: string) {
    const mode = next as ChatStreamFold;
    await patchSettings({ output: { chatStreamFold: mode } }, m.system_chat_stream_fold_saved());
  }
</script>

<div class="space-y-6" data-testid="settings-chat">
  <div id="chat-stream-settings" class="scroll-mt-16">
    <SettingsSection title={m.system_chat_stream_title()} description={m.system_chat_stream_desc()} id="chat-stream-title">
      <SettingsRow label={m.system_chat_stream_fold_label()} description={m.system_chat_stream_fold_desc()}>
        {#snippet control()}
          <div class="w-44 max-w-full">
            <SelectField
              testid="chat-stream-fold"
              ariaLabel={m.system_chat_stream_fold_aria()}
              value={foldMode}
              options={foldOptions}
              onchange={(v) => void saveFold(v)}
            />
          </div>
        {/snippet}
      </SettingsRow>
      <p class="m-0 pt-2 pb-3 text-xs text-muted-foreground" data-testid="chat-stream-fold-hint">
        {foldHints[foldMode]()}
      </p>
    </SettingsSection>
  </div>

  <div id="settings-chat-bubble" class="scroll-mt-16">
    <BubbleSettings />
  </div>
</div>
