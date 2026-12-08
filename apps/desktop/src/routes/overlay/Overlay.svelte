<script lang="ts">
  // 覆盖层的穿透层（ADR 074）：一个整屏透明、点击穿透、不抢焦点的窗口，按图层从下往上叠——弹幕轨（顶部飘字，ADR 061）、
  // 屏幕标注（框、圆圈、箭头、短文字、高亮）。media 层只留槽位（0.2.0 不做）。两层都空时后端把窗口藏起来。
  import Danmaku from "./Danmaku.svelte";
  import Annotations from "./Annotations.svelte";
  import RadialMenu from "./RadialMenu.svelte";
</script>

<Danmaku />
<Annotations />
<RadialMenu />
