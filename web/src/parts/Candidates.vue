<script setup lang="ts">
import type { Candidate } from '../api'

/** 每个人物像哪些角色，编号对应数字键 */
const props = defineProps<{ people: { candidates: (Candidate & { key: number })[] }[]; chosen: number[]; limits: { high: number; maybe: number } }>()
const emit = defineEmits<{ toggle: [album: number] }>()
const closeness = (d: number) => (d <= props.limits.high ? '很像' : d <= props.limits.maybe ? '有点像' : '不太像')
</script>

<template>
  <div v-for="(p, i) in people" :key="i" class="person">
    <h3 v-if="people.length > 1" class="small muted">人物 {{ i + 1 }}</h3>
    <button v-for="c in p.candidates" :key="c.album_id" class="plain candidate" data-pick :aria-pressed="chosen.includes(c.album_id)" @click="emit('toggle', c.album_id)">
      <kbd class="keys">{{ c.key }}</kbd><span class="grow">{{ c.name }}</span>
      <span class="small muted" :title="`距离 ${c.distance.toFixed(3)}，越小越像`">{{ closeness(c.distance) }}</span>
    </button>
    <p v-if="!p.candidates.length" class="muted small">没有相似的角色</p>
  </div>
</template>

<style scoped>
.person { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
.candidate { display: flex; align-items: center; gap: 10px; padding: 9px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--panel); }
.candidate:hover { border-color: var(--accent); }
.candidate[aria-pressed="true"] { border-color: var(--accent); background: var(--accent-soft); color: var(--accent); font-weight: 600; }
</style>
