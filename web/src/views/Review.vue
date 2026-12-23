<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GroupReview from '../parts/GroupReview.vue'
import SingleReview from '../parts/SingleReview.vue'
import { num, store } from '../store'

type Tab = 'high' | 'maybe' | 'unknown' | 'ignored'
const tabs: { id: Tab; name: string; hint: string }[] = [
  { id: 'high', name: '高把握', hint: '按角色分组，拿不准的移到待确认，其余一起加入' },
  { id: 'maybe', name: '待确认', hint: '不太确定，逐张选择角色' },
  { id: 'unknown', name: '未识别', hint: '和现有角色都不像' },
  { id: 'ignored', name: '已忽略', hint: '不需要归类的照片，可以放回审核' },
]
const tab = ref<Tab>('high')
const count = (t: Tab) => store.summary?.[t] ?? 0
// 首次打开时，直接进入有内容的一栏
const stop = watch(() => store.summary, (s) => {
  if (!s) return
  if (!s.high && s.maybe) tab.value = 'maybe'
  queueMicrotask(() => stop())
}, { immediate: true })
const hint = computed(() => tabs.find((t) => t.id === tab.value)!.hint)
</script>

<template>
  <div class="tabs" role="tablist" aria-label="审核分类">
    <button v-for="t in tabs" :key="t.id" class="plain" role="tab" :aria-selected="tab === t.id" @click="tab = t.id">
      {{ t.name }} <span class="num muted">{{ num(count(t.id)) }}</span>
    </button>
    <span class="muted small hint">{{ hint }}</span>
  </div>
  <GroupReview v-if="tab === 'high'" />
  <SingleReview v-else :key="tab" :tier="tab" />
</template>

<style scoped>
.tabs { display: flex; align-items: center; gap: 6px; padding: 12px 20px; }
.tabs button { padding: 5px 13px; border-radius: 7px; white-space: nowrap; }
.tabs button:hover { background: var(--hole); }
.tabs [aria-selected="true"] { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
.tabs [aria-selected="true"] span { color: inherit; font-weight: 400; }
.hint { margin-left: 10px; }
@media (max-width: 720px) { .tabs { padding: 10px 14px; gap: 2px; } .tabs button { padding: 5px 8px; } .hint { display: none; } }
</style>
