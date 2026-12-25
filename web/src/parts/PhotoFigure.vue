<script setup lang="ts">
import { ref } from 'vue'
import { image, type Photo } from '../api'

/** 逐张处理时的大图。人物编号与候选列表对应；只有一个人时不需要标出是谁，除非太小不好找。 */
defineProps<{ photo: Photo }>()
const size = ref<[number, number] | null>(null)
const broken = ref(false)
const loaded = (e: Event) => { const i = e.target as HTMLImageElement; size.value = [i.naturalWidth, i.naturalHeight] }
</script>

<template>
  <figure :class="{ broken }">
    <p v-if="broken">缩略图读取失败</p>
    <img v-else :src="image(photo.id, 'm')" :alt="photo.name" @load="loaded" @error="broken = true" />
    <svg v-if="size && (photo.people.length > 1 || photo.why === 'small')" :viewBox="`0 0 ${size[0]} ${size[1]}`" aria-hidden="true">
      <g v-for="(p, i) in photo.people" :key="i">
        <rect class="line" :x="p.bbox.x0" :y="p.bbox.y0" :width="p.bbox.x1 - p.bbox.x0" :height="p.bbox.y1 - p.bbox.y0" />
        <rect class="line thin" :x="p.bbox.x0" :y="p.bbox.y0" :width="p.bbox.x1 - p.bbox.x0" :height="p.bbox.y1 - p.bbox.y0" />
        <rect class="no" :x="p.bbox.x0" :y="p.bbox.y0" :width="size[1] * .045" :height="size[1] * .045" />
        <text :x="p.bbox.x0 + size[1] * .0225" :y="p.bbox.y0 + size[1] * .0235" :font-size="size[1] * .032">{{ i + 1 }}</text>
      </g>
    </svg>
  </figure>
</template>

<style scoped>
figure { position: relative; min-height: 0; overflow: hidden; background: var(--ef-chip); }
img, svg { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.broken { display: grid; place-items: center; background: var(--ef-hatch); }
/* 深线衬在亮线下面，图片深浅都看得清 */
.line { fill: none; stroke: #161616; stroke-width: 4; vector-effect: non-scaling-stroke; }
.thin { stroke: #ffffff; stroke-width: 2; }
.no { fill: #161616; }
text { fill: #ffffff; font-weight: 700; text-anchor: middle; dominant-baseline: central; }
</style>
