<script lang="ts">
  // 设置卡里的一行：左边标题与 ⓘ 说明气泡（默认收起），右边控件；stacked 时控件在下方占满一行。
  import type { Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import { cn } from "$lib/utils";

  let {
    label,
    description = "",
    hint = "",
    inlineDescription = false,
    labelSuffix,
    control,
    children,
    stacked = false,
    for: forId,
    testid,
    helpTestid,
    class: className = "",
    ...restProps
  }: Omit<HTMLAttributes<HTMLDivElement>, "children"> & {
    label: string;
    description?: string | Snippet;
    /** 外露的极短副信息（例如数值范围 0–60）。 */
    hint?: string;
    /** 为 true 时直接内联展示说明（仅用于必须直出的实时状态/警告场景）。 */
    inlineDescription?: boolean;
    /** 标题后的紧凑后缀（例如必填标记）。 */
    labelSuffix?: Snippet;
    /** 右侧（或下方）的控件。 */
    control?: Snippet;
    /** 额外内容（显示在行的下方）。 */
    children?: Snippet;
    stacked?: boolean;
    /** 标题关联的控件 id。 */
    for?: string;
    testid?: string;
    /** ⓘ 帮助气泡触发按钮的 testid（默认在 testid 存在时为 `${testid}-help`）。 */
    helpTestid?: string;
    class?: string;
  } = $props();

  const hasDescription = $derived(
    (typeof description === "string" && description.length > 0) || typeof description === "function",
  );
  const resolvedHelpTestid = $derived(helpTestid ?? (testid ? `${testid}-help` : undefined));
</script>

<div class={cn("py-3.5", className)} data-testid={testid} {...restProps}>
  <div class="flex {stacked ? 'flex-col gap-2.5' : 'flex-wrap items-center justify-between gap-x-6 gap-y-2'}">
    <div class="min-w-0 {stacked ? '' : 'max-w-md flex-1'}">
      <div class="flex flex-wrap items-center gap-1.5">
        {#if forId}<label for={forId} class="cursor-pointer text-[13px] font-medium text-foreground">{label}</label>
        {:else}<p class="m-0 text-[13px] font-medium text-foreground">{label}</p>{/if}
        {#if labelSuffix}{@render labelSuffix()}{/if}
        {#if hasDescription && !inlineDescription}
          <HelpTip
            content={description}
            testid={resolvedHelpTestid}
          />
        {/if}
      </div>
      {#if hint}
        <p class="mt-0.5 mb-0 text-[11px] text-muted-foreground">{hint}</p>
      {/if}
      {#if hasDescription && inlineDescription}
        {#if typeof description === "string"}
          <p class="mt-0.5 mb-0 text-xs leading-relaxed text-muted-foreground">{description}</p>
        {:else if typeof description === "function"}
          <div class="mt-0.5 text-xs leading-relaxed text-muted-foreground">{@render description()}</div>
        {/if}
      {/if}
    </div>
    {#if control}<div class="min-w-0 {stacked ? 'w-full' : 'shrink-0'}">{@render control()}</div>{/if}
  </div>
  {#if children}<div class="mt-2.5">{@render children()}</div>{/if}
</div>
