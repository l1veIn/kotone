<script lang="ts">
  // 自带的自动化放的卡片取不到数据时（第 4 步 8b-2 审查后，ADR 066“聊天里的卡片是那一刻的快照”）：插件存下的那一刻也没了
  // （太早的卡片、存不进去的），显示卡片上那一行字，不是“还没开始”这类占位的话。卡片里一行；全屏在页面中间。
  import Icon from "./Icon.svelte";

  let { text, inline = false }: { text: string; inline?: boolean } = $props();
</script>

{#if inline}
  <p class="card-line" data-testid="lol-card-fallback">{text}</p>
{:else}
  <div class="empty-state" data-testid="lol-card-fallback">
    <Icon name="map" />
    <p>{text}</p>
  </div>
{/if}
