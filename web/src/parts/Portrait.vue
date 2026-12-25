<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { image, type Album } from '../api'

/**
 * 角色的样子：取相册封面，对准人物的头部。没有人物位置时对准画面上方。
 * 用 CSS 变量 --head 设定头和肩占容器高度的几成：头像是 1，大图可以小一些。画框放不下时对准脸，不对准头顶。
 */
const props = defineProps<{ album?: Album; size?: 's' | 'm' }>()
const shown = ref<Record<string, number>>()
watch(() => props.album?.cover, () => { shown.value = undefined })
const src = computed(() => props.album?.cover && image(props.album.cover, props.size ?? 's'))

function loaded(e: Event) {
  const i = e.target as HTMLImageElement
  const ratio = i.naturalWidth / i.naturalHeight
  const person = props.album?.person
  if (!person) return void (shown.value = { '--ratio': ratio, '--x': 0.5, '--top': 0, '--side': 1 })
  const { x0, y0, x1, y1 } = person.bbox
  const [w, h] = [x1 - x0, y1 - y0]
  const width = Math.sqrt((w * h * ratio) / person.area) // 识别时那张缩略图的宽度
  const side = Math.min(w, h, Math.max(h * 0.7, w * 0.85)) // 头和肩大约在人物上方这么大的方块里；人物越宽，多半离得越近，头也越大
  shown.value = { '--ratio': ratio, '--x': (x0 + x1) / 2 / width, '--top': (y0 / width) * ratio, '--side': side / width }
}
</script>

<template>
  <span class="portrait" aria-hidden="true">
    <img v-if="src" :key="src" :src="src" alt="" loading="lazy" decoding="async" :style="shown" :class="{ shown }" @load="loaded" />
  </span>
</template>

<style scoped>
.portrait { position: relative; display: block; overflow: hidden; container-type: size; background: var(--ef-chip); }
img { position: absolute; width: 100%; height: 100%; opacity: 0; }
/* 至少铺满，头部太小就放大一些；从头顶开始显示，放不下时下移到脸的位置，但不露出图片以外的地方 */
.shown {
  --w: max(100cqw, 100cqh * var(--ratio), min(100cqh * var(--head, 1) / var(--side), 350cqw)); --h: calc(var(--w) / var(--ratio));
  left: clamp(100cqw - var(--w), 50cqw - var(--x) * var(--w), 0px); top: clamp(100cqh - var(--h), min(0px, 50cqh - 0.45 * var(--side) * var(--w)) - var(--top) * var(--h), 0px);
  width: var(--w); height: var(--h); max-width: none; opacity: 1;
}
</style>
