<script setup lang="ts">
import { computed } from 'vue'
import type { DupPhoto } from '../api'

/** 与建议保留的那张相比有多像 */
const props = defineProps<{ photo: DupPhoto }>()
/** 向下取整到 0.1%，有差别的不显示成 100% */
const percent = (v: number, exact = false) => `${Math.min(Math.floor(v * 1000) / 10, exact ? 100 : 99.9)}%`
const text = computed(() => {
  const m = props.photo.match
  if (!m) return '建议保留'
  if (m.kind === 'same') return `相似度 ${percent(m.score, true)}`
  if (m.overlap < 0.985) return `画面重合 ${percent(m.overlap)}，重合处 ${percent(m.score)} 相同`
  return `相似度 ${percent(m.score)}，局部不同`
})
</script>

<template>
  <p class="like"><b v-if="!photo.match">{{ text }}</b><template v-else>{{ text }}</template></p>
</template>

<style scoped>
.like { color: var(--ef-ink); font-weight: 700; font-variant-numeric: tabular-nums; }
b { padding: 0.1em 0.45em; background: var(--ef-ink); color: var(--ef-panel); }
</style>
