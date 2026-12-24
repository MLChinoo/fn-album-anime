<script setup lang="ts">
import { NButton, NSpin } from 'naive-ui'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import type { Photo } from '../api'
import PhotoTile from './PhotoTile.vue'

/** 图片墙：成批选中照片，插槽放操作按钮 */
const props = defineProps<{ photos: Photo[]; more: boolean; loading: boolean }>()
const emit = defineEmits<{ open: [index: number]; more: [] }>()
const picked = defineModel<Set<number>>('picked', { required: true })
const pick = (id: number) => { if (!picked.value.delete(id)) picked.value.add(id) }
const allPicked = computed(() => props.photos.every((p) => picked.value.has(p.id)))
const pickAll = () => { picked.value = new Set(allPicked.value ? [] : props.photos.map((p) => p.id)) }

const end = ref<HTMLElement>()
const seen = new IntersectionObserver((e) => { if (e[0].isIntersecting) emit('more') }, { rootMargin: '600px' })
onMounted(() => seen.observe(end.value!))
// 窗口很大时，载入一页后末尾仍在附近，不会再有通知；重新观察一次才能接着载入
watch(() => props.photos.length, () => { seen.disconnect(); if (end.value) seen.observe(end.value) }, { flush: 'post' })
onUnmounted(() => seen.disconnect())
</script>

<template>
  <section>
    <div class="bar pinned">
      <NButton size="small" @click="pickAll">{{ allPicked ? '取消全选' : `选中已显示的 ${photos.length} 张` }}</NButton>
      <span class="grow muted small">{{ picked.size ? `已选 ${picked.size} 张` : '点一下选中，点右下角逐张处理' }}</span>
      <slot />
    </div>
    <ul class="wall">
      <li v-for="(p, i) in photos" :key="p.id" :class="{ on: picked.has(p.id) }">
        <PhotoTile :id="p.id" :label="p.name" :pressed="picked.has(p.id)" :zoom-label="`逐张处理，从 ${p.name} 开始`" @toggle="pick(p.id)" @zoom="emit('open', i)">
          <span v-if="picked.has(p.id)" class="check" aria-hidden="true"><svg viewBox="0 0 16 16"><path d="m3.5 8.5 3 3 6-7" /></svg></span>
        </PhotoTile>
      </li>
    </ul>
    <div ref="end" class="empty"><NSpin v-if="loading" size="small" /><span v-else-if="!more" class="muted small">没有更多了</span></div>
  </section>
</template>

<style scoped>
section { padding: 0 20px 60px; }
.bar { display: flex; align-items: center; gap: 10px; padding: 8px 0; }
.wall { margin-top: 4px; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); }
.wall .on > .tile, .wall .tile:focus-within { outline: 3px solid var(--accent); outline-offset: 0; }
.check { position: absolute; left: 6px; top: 6px; width: 24px; height: 24px; border-radius: 12px; background: var(--accent); display: grid; place-items: center; }
.check svg { width: 15px; fill: none; stroke: #fff; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
@media (max-width: 720px) {
  section { padding: 0 14px 20px; }
  .bar { flex-wrap: wrap; }
  .bar .grow { order: 4; flex-basis: 100%; }
  .wall { grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: 6px; }
}
</style>
