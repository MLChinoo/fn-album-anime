<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { Album } from '../api'

/**
 * 相册封面：和飞牛用同一张图，也一样居中铺满。
 * big 是大图，画框比照片扁得多，居中会切掉头，所以对准封面里的人物；不知道人物在哪里时对准偏上的位置。
 */
const props = defineProps<{ album?: Album; big?: boolean }>()
const src = computed(() => props.album?.cover && `/api/${props.album.cover}/${props.big ? 'm' : 's'}`)
/** 人物在大图里的位置，载入后才算得出 */
const at = ref<Record<string, number>>()
watch(src, () => { at.value = undefined })

function loaded(e: Event) {
  const i = e.target as HTMLImageElement
  const ratio = i.naturalWidth / i.naturalHeight
  const person = props.album?.person
  if (!person) return void (at.value = {})
  const { x0, y0, x1, y1 } = person.bbox
  const [w, h] = [x1 - x0, y1 - y0]
  const width = Math.sqrt((w * h * ratio) / person.area) // 识别时那张缩略图的宽度
  const side = Math.min(w, h, Math.max(h * 0.7, w * 0.85)) // 头和肩大约在人物上方这么大的方块里；人物越宽，多半离得越近，头也越大
  at.value = { '--ratio': ratio, '--x': (x0 + x1) / 2 / width, '--top': (y0 / width) * ratio, '--side': side / width }
}
</script>

<template>
  <span class="portrait" aria-hidden="true">
    <img v-if="src" :key="src" :src="src" alt="" loading="lazy" decoding="async" :class="{ big, ready: at, person: at?.['--side'] }" :style="at" @load="loaded" />
  </span>
</template>

<style scoped>
.portrait { display: block; overflow: hidden; container-type: size; background: var(--ef-chip); }
img { display: block; width: 100%; height: 100%; object-fit: cover; }
.big { object-position: 50% 20%; }
.big:not(.ready) { opacity: 0; }
/* 头和肩放在画框里稍微偏上的地方，但不露出图片以外的地方 */
.big.person {
  --w: max(100cqw, 100cqh * var(--ratio)); --h: calc(var(--w) / var(--ratio));
  object-position: clamp(100cqw - var(--w), 50cqw - var(--x) * var(--w), 0px) clamp(100cqh - var(--h), 0.4 * (100cqh - var(--side) * var(--w)) - var(--top) * var(--h), 0px);
}
</style>
