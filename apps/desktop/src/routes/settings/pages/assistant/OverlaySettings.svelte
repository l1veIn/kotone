<script lang="ts">
  // 覆盖层设置（config.json `output.overlay`）：防录屏捕获开关（默认允许 OBS 捕捉）与锁定显示屏幕。
  import { onMount } from "svelte";
  import { RefreshCw } from "@lucide/svelte";
  import SettingsRow from "../../../../lib/components/settings/SettingsRow.svelte";
  import SelectField from "../../../../lib/components/settings/SelectField.svelte";
  import { Switch } from "$lib/components/ui/switch";
  import { Button } from "$lib/components/ui/button";
  import { listOverlayMonitors } from "../../../../lib/overlay";
  import { patchSettings, settingsStore } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import type { OverlayConfig, OverlayMonitorInfo } from "../../../../lib/ipc";

  let saving = $state(false);
  let loadingMonitors = $state(false);
  let monitors = $state<OverlayMonitorInfo[]>([]);

  const overlay = $derived<OverlayConfig>($settingsStore?.output?.overlay ?? {});
  const hideFromCapture = $derived(overlay.hideFromCapture ?? false);
  const currentMonitor = $derived(overlay.monitor ?? "");

  const monitorOptions = $derived.by(() => {
    const base = [
      { value: "", label: m.companion_overlay_monitor_auto() },
      { value: "primary", label: m.companion_overlay_monitor_primary() },
      ...(Array.isArray(monitors) ? monitors : []).map((mon) => ({ value: mon.id, label: mon.name })),
    ];
    if (
      currentMonitor &&
      currentMonitor !== "auto" &&
      !base.some((item) => item.value === currentMonitor)
    ) {
      base.push({
        value: currentMonitor,
        label: m.companion_overlay_monitor_custom({ id: currentMonitor }),
      });
    }
    return base;
  });

  async function refreshMonitors() {
    if (loadingMonitors) return;
    loadingMonitors = true;
    try {
      monitors = await listOverlayMonitors();
    } catch {
      monitors = [];
    } finally {
      loadingMonitors = false;
    }
  }

  async function save(patch: Partial<OverlayConfig>, message: string) {
    if (saving) return;
    saving = true;
    try {
      await patchSettings({ output: { overlay: patch } }, message);
    } finally {
      saving = false;
    }
  }

  onMount(() => {
    void refreshMonitors();
  });
</script>

<section class="space-y-2 py-4" data-testid="overlay-settings" aria-labelledby="overlay-settings-title">
  <div>
    <h3 id="overlay-settings-title" class="m-0 text-[13px] font-medium text-foreground">{m.companion_overlay_title()}</h3>
    <p class="mt-0.5 mb-0 text-xs text-muted-foreground">{m.companion_overlay_desc()}</p>
  </div>

  <SettingsRow
    label={m.companion_overlay_hide_capture_label()}
    description={m.companion_overlay_hide_capture_desc()}
  >
    {#snippet control()}
      <Switch
        data-testid="overlay-hide-capture"
        aria-label={m.companion_overlay_hide_capture_label()}
        disabled={saving}
        bind:checked={
          () => hideFromCapture,
          (checked) =>
            void save(
              { hideFromCapture: checked },
              checked
                ? m.companion_overlay_hide_capture_on()
                : m.companion_overlay_hide_capture_off(),
            )
        }
      />
    {/snippet}
  </SettingsRow>

  <SettingsRow
    label={m.companion_overlay_monitor_label()}
    description={m.companion_overlay_monitor_desc()}
  >
    {#snippet control()}
      <div class="flex items-center gap-2">
        <div class="w-60 max-w-full">
          <SelectField
            testid="overlay-monitor-select"
            ariaLabel={m.companion_overlay_monitor_aria()}
            value={currentMonitor === "auto" ? "" : currentMonitor}
            options={monitorOptions}
            disabled={saving}
            onchange={(value) =>
              void save({ monitor: value }, m.companion_overlay_monitor_saved())
            }
          />
        </div>
        <Button
          size="sm"
          variant="outline"
          disabled={loadingMonitors}
          title={m.companion_overlay_monitor_refresh()}
          aria-label={m.companion_overlay_monitor_refresh()}
          onclick={() => void refreshMonitors()}
        >
          <RefreshCw class={`size-3.5 ${loadingMonitors ? "animate-spin" : ""}`} />
        </Button>
      </div>
    {/snippet}
  </SettingsRow>
</section>
