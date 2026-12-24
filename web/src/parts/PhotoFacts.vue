<script setup lang="ts">
import { computed } from 'vue'
import type { DupGroup, DupPhoto } from '../api'
import { taken } from '../store'

/** 一张照片的详细信息；分辨率或大小不同时，标出组内最大的 */
const props = defineProps<{ photo: DupPhoto; group: DupGroup }>()
const bytes = (n: number) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`)
const area = (p: DupPhoto) => p.width * p.height
const top = (of: (p: DupPhoto) => number) => {
  const all = props.group.photos.map(of)
  return of(props.photo) > 0 && of(props.photo) === Math.max(...all) && Math.min(...all) < Math.max(...all)
}
const best = computed(() => ({ area: top(area), size: top((p) => p.size) }))
</script>

<template>
  <dl class="small num">
    <dt>文件名</dt><dd>{{ photo.name }}</dd>
    <dt>时间</dt><dd>{{ taken(photo.taken) }}</dd>
    <dt>格式</dt><dd>{{ photo.kind.toUpperCase() || '未知' }}{{ photo.live ? '，动态照片' : '' }}</dd>
    <dt>分辨率</dt><dd :class="{ best: best.area }">{{ area(photo) ? `${photo.width}×${photo.height}` : '未知' }}<span v-if="best.area" class="tag">最高</span></dd>
    <dt>大小</dt><dd :class="{ best: best.size }">{{ photo.size ? bytes(photo.size) : '未知' }}<span v-if="best.size" class="tag">最大</span></dd>
    <dt>相册</dt><dd>{{ photo.albums.length ? photo.albums.join('、') : '未归类' }}</dd>
  </dl>
</template>

<style scoped>
dl { margin: 0; display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 1px 8px; }
dt { color: var(--muted); white-space: nowrap; }
dd { margin: 0; overflow-wrap: anywhere; }
.best { font-weight: 600; }
.tag { margin-left: 6px; padding: 0 5px; border-radius: 4px; background: var(--accent-soft); color: var(--accent); font-weight: 400; white-space: nowrap; }
</style>
