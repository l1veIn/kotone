<script lang="ts">
  // 按入参声明填运行时的值：没填的用缺省值；没有缺省值的是必填。
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import type { ParamSpec } from "../../../../lib/automation";
  import ParamInput from "./ParamInput.svelte";
  import { m } from "$lib/paraglide/messages.js";

  let { params, values, disabled = false, prefix = "", onchange }: {
    params: ParamSpec[]; values: Record<string, unknown>; disabled?: boolean; prefix?: string;
    onchange: (values: Record<string, unknown>) => void;
  } = $props();

  function describe(value: unknown): string {
    if (value === undefined || value === null) return "";
    if (typeof value === "object") {
      if ("image" in (value as object)) return m.auto_args_value_image();
      return JSON.stringify(value);
    }
    return String(value);
  }

  function set(name: string, value: unknown) {
    const next = { ...values };
    if (value === undefined) delete next[name];
    else next[name] = value;
    onchange(next);
  }
</script>

{#if params.length}
  <div class="flex flex-col gap-2">
    {#each params as spec (spec.name)}
      {@const required = spec.default === undefined || spec.default === null}
      {@const displayLabel = spec.label || spec.name}
      <div class="flex flex-wrap items-center gap-3" data-testid="auto-arg-row" data-param={spec.name}>
        <span class="flex w-28 shrink-0 items-center gap-1 text-[13px] text-foreground">
          <span class="truncate">{displayLabel}{#if required}<span class="text-brand-pink"> *</span>{/if}</span>
          {#if spec.description}
            <HelpTip
              content={spec.description}
              testid={`auto-arg-${spec.name}-help`}
            />
          {/if}
        </span>
        <ParamInput {spec} {disabled} label={`${prefix}${displayLabel}`}
          value={values[spec.name]} onchange={(value) => set(spec.name, value)} />
        {#if !required && values[spec.name] === undefined}
          <span class="text-xs text-muted-foreground/80">{m.auto_args_default({ value: describe(spec.default) })}</span>
        {/if}
      </div>
    {/each}
  </div>
{:else}
  <p class="m-0 text-xs text-muted-foreground">{m.auto_args_none()}</p>
{/if}
