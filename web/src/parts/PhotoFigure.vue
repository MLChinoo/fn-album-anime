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
  <figure>
    <p v-if="broken" class="broken muted">缩略图读取失败</p>
    <img v-else :src="image(photo.id, 'm')" :alt="photo.name" @load="loaded" @error="broken = true" />
    <svg v-if="size && (photo.people.length > 1 || photo.why === 'small')" :viewBox="`0 0 ${size[0]} ${size[1]}`" aria-hidden="true">
      <g v-for="(p, i) in photo.people" :key="i">
        <rect :x="p.bbox.x0" :y="p.bbox.y0" :width="p.bbox.x1 - p.bbox.x0" :height="p.bbox.y1 - p.bbox.y0" />
        <circle :cx="p.bbox.x0 + size[1] * .024" :cy="p.bbox.y0 + size[1] * .024" :r="size[1] * .02" />
        <text :x="p.bbox.x0 + size[1] * .024" :y="p.bbox.y0 + size[1] * .024" :font-size="size[1] * .026">{{ i + 1 }}</text>
      </g>
    </svg>
  </figure>
</template>

<style scoped>
figure { margin: 0; position: relative; min-height: 0; border-radius: 10px; overflow: hidden; background: var(--hole); }
img, svg { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.broken { position: absolute; inset: 0; display: grid; place-items: center; }
rect { fill: none; stroke: #fff; stroke-width: 2; vector-effect: non-scaling-stroke; filter: drop-shadow(0 0 1px #000); }
circle { fill: #14161b; stroke: #fff; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
text { fill: #fff; font-weight: 600; text-anchor: middle; dominant-baseline: central; }
@media (max-width: 820px) { figure { height: 46dvh; margin-bottom: 12px; } }
</style>
