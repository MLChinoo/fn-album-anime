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
  <dl>
    <dt>文件名</dt><dd>{{ photo.name }}</dd>
    <dt>时间</dt><dd>{{ taken(photo.taken) }}</dd>
    <dt>格式</dt><dd>{{ photo.kind.toUpperCase() || '未知' }}{{ photo.live ? '，动态照片' : '' }}</dd>
    <dt>分辨率</dt><dd :class="{ best: best.area }">{{ area(photo) ? `${photo.width}×${photo.height}` : '未知' }}<span v-if="best.area" class="ef-state">最高</span></dd>
    <dt>大小</dt><dd :class="{ best: best.size }">{{ photo.size ? bytes(photo.size) : '未知' }}<span v-if="best.size" class="ef-state">最大</span></dd>
    <dt>相册</dt><dd>{{ photo.albums.length ? photo.albums.join('、') : '未归类' }}</dd>
  </dl>
</template>

<style scoped>
dl { display: grid; grid-template-columns: auto minmax(0, 1fr); font-size: 0.8rem; line-height: 1.5; font-variant-numeric: tabular-nums; }
dt, dd { padding: 0.2rem 0; border-bottom: 1px solid var(--ef-rule); }
dt { padding-right: 0.7rem; color: var(--ef-ink-2); white-space: nowrap; }
dd { overflow-wrap: anywhere; }
/* 文件名用窄一些的字，尽量不断开 */
dd:first-of-type { font-stretch: 78%; }
.best { font-weight: 700; }
.ef-state { margin-left: 0.5em; font-weight: 500; }
@media (max-width: 719px) {
  dt:first-of-type { display: none; }
  dd:first-of-type { grid-column: 1 / -1; }
  dd { font-stretch: 85%; }
}
</style>
