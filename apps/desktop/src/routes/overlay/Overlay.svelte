<script lang="ts">
  // 覆盖层的穿透层（ADR 074）：一个整屏透明、点击穿透、不抢焦点的窗口，按图层从下往上叠——
  // 弹幕轨（多轨并发飘字）、屏幕标注（矢量框/实色遮罩/圆圈/箭头/多行文字/高亮）、贴图媒体（PNG/JPG/WebP/GIF）、快捷轮盘。
  // 全空时后端把窗口连同 WebView2 控制器一起隐藏。
  import Danmaku from "./Danmaku.svelte";
  import Annotations from "./Annotations.svelte";
  import Media from "./Media.svelte";
  import RadialMenu from "./RadialMenu.svelte";
</script>

<Danmaku />
<Annotations />
<Media />
<RadialMenu />
