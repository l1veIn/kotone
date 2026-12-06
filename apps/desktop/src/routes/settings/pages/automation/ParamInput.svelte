<script lang="ts">
  // 一个入参的输入控件（运行时填值、编辑器里填缺省值共用），与设置页和插件设置表单统一控件风格。
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import { Input } from "$lib/components/ui/input";
  import { Switch } from "$lib/components/ui/switch";
  import type { Color, ParamSpec, Region } from "../../../../lib/automation";
  import { m } from "$lib/paraglide/messages.js";

  let { spec, value, label, disabled = false, onchange }: {
    spec: ParamSpec; value: unknown; label: string; disabled?: boolean; onchange: (value: unknown) => void;
  } = $props();

  const region = $derived((value ?? { x: 0, y: 0, w: 0.2, h: 0.2 }) as Region);
  const hex = $derived.by(() => {
    const c = value as Color | undefined;
    if (!c || typeof c.r !== "number") return "#ffffff";
    return `#${[c.r, c.g, c.b].map((n) => Math.max(0, Math.min(255, n)).toString(16).padStart(2, "0")).join("")}`;
  });

  function fromHex(text: string): Color {
    return { r: parseInt(text.slice(1, 3), 16), g: parseInt(text.slice(3, 5), 16), b: parseInt(text.slice(5, 7), 16) };
  }

  function setRegion(key: keyof Region, raw: string) {
    const n = Number(raw);
    if (Number.isFinite(n)) onchange({ ...region, [key]: n });
  }
</script>

{#if spec.type === "number"}
  <Input
    class="w-32 bg-background/60 text-[13px]"
    type="number"
    aria-label={label}
    {disabled}
    min={spec.min ?? undefined}
    max={spec.max ?? undefined}
    step={spec.integer ? 1 : "any"}
    value={typeof value === "number" ? String(value) : ""}
    onchange={(event) => {
      const raw = event.currentTarget.value;
      onchange(raw === "" ? undefined : Number(raw));
    }}
  />
{:else if spec.type === "text"}
  <Input
    class="w-60 max-w-full bg-background/60 text-[13px]"
    aria-label={label}
    {disabled}
    maxlength={spec.maxLength ?? 200}
    value={typeof value === "string" ? value : ""}
    onchange={(event) => onchange(event.currentTarget.value === "" ? undefined : event.currentTarget.value)}
  />
{:else if spec.type === "key"}
  <Input
    class="w-32 bg-background/60 text-[13px]"
    aria-label={label}
    {disabled}
    maxlength={32}
    placeholder={m.auto_param_key_placeholder()}
    value={typeof value === "string" ? value : ""}
    onchange={(event) => onchange(event.currentTarget.value.trim() === "" ? undefined : event.currentTarget.value.trim())}
  />
{:else if spec.type === "boolean"}
  <Switch
    aria-label={label}
    {disabled}
    bind:checked={() => value === true, (next) => onchange(next)}
  />
{:else if spec.type === "choice"}
  <div class="w-48">
    <SelectField
      ariaLabel={label}
      {disabled}
      value={typeof value === "string" ? value : ""}
      options={[{ value: "", label: m.auto_param_choice_unselected() }, ...(spec.options ?? []).map((o) => ({ value: o, label: o }))]}
      onchange={(next) => onchange(next === "" ? undefined : next)}
    />
  </div>
{:else if spec.type === "region"}
  <div class="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground" role="group" aria-label={label}>
    {#each [["x", m.auto_param_region_x()], ["y", m.auto_param_region_y()], ["w", m.auto_param_region_w()], ["h", m.auto_param_region_h()]] as [key, name]}
      <label class="flex items-center gap-1">
        {name}
        <Input
          class="w-16 bg-background/60 text-[13px]"
          type="number"
          min={0}
          max={1}
          step={0.01}
          {disabled}
          aria-label={`${label} ${name}`}
          value={value ? String(region[key as keyof Region]) : ""}
          onchange={(event) => setRegion(key as keyof Region, event.currentTarget.value)}
        />
      </label>
    {/each}
    <span class="text-muted-foreground/75">{m.auto_param_region_hint()}</span>
  </div>
{:else if spec.type === "color"}
  <input
    type="color"
    class="h-8 w-12 cursor-pointer rounded-lg border border-input bg-transparent p-0.5"
    aria-label={label}
    {disabled}
    value={hex}
    onchange={(event) => onchange(fromHex(event.currentTarget.value))}
  />
{:else}
  <span class="text-xs text-muted-foreground">
    {value && typeof value === "object" && "image" in value ? m.auto_param_image_set() : m.auto_param_image_unset()}
  </span>
{/if}
