<script lang="ts">
  // 开关行：透传 SettingsRow + shadcn-svelte Switch（说明自动收进 ⓘ 气泡，行为与全站设置行完全统一）。
  import { Switch } from "$lib/components/ui/switch";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";

  let {
    checked,
    label,
    desc = "",
    ariaLabel = label,
    disabled = false,
    testid,
    class: className = "py-0",
    onchange,
  }: {
    checked: boolean;
    label: string;
    desc?: string;
    ariaLabel?: string;
    disabled?: boolean;
    testid?: string;
    class?: string;
    onchange: (checked: boolean) => void;
  } = $props();
  const id = `toggle-${Math.random().toString(36).slice(2, 9)}`;
</script>

<SettingsRow
  {label}
  description={desc}
  for={id}
  helpTestid={testid ? `${testid}-help` : undefined}
  class={className}
>
  {#snippet control()}
    <!-- 受控：显示的总是传进来的值，保存失败时不会停在错误的位置 -->
    <Switch {id} bind:checked={() => checked, (next) => onchange(next)} aria-label={ariaLabel} data-testid={testid} {disabled} />
  {/snippet}
</SettingsRow>
