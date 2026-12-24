<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GroupReview from '../parts/GroupReview.vue'
import SingleReview from '../parts/SingleReview.vue'
import type { Why } from '../api'
import { num, store } from '../store'

type Tab = 'high' | 'maybe' | 'unknown' | 'ignored'
const tabs: { id: Tab; name: string; hint: string }[] = [
  { id: 'high', name: '高把握', hint: '按角色分组，拿不准的移到待确认，其余一起加入' },
  { id: 'maybe', name: '待确认', hint: '不太确定，逐张选择角色' },
  { id: 'unknown', name: '未识别', hint: '范围内没认出角色的照片都在这里，一张不漏' },
  { id: 'ignored', name: '已忽略', hint: '不需要归类的照片，可以放回审核' },
]
const tab = ref<Tab>('high')
const reasons: { id: Why | ''; name: string }[] = [
  { id: '', name: '全部' }, { id: 'other', name: '都不像' }, { id: 'real', name: '可能是实拍' }, { id: 'small', name: '人物太小' }, { id: 'failed', name: '读不出图片' },
]
const why = ref<Why | ''>('')
const amount = (w: Why | '') => (w ? store.summary?.why[w] : store.summary?.unknown) ?? 0
/** 只列出有照片的原因；正在看的那一项处理完也不突然消失 */
const shown = computed(() => reasons.filter((r) => !r.id || r.id === why.value || amount(r.id)))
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
  <div v-if="tab === 'unknown' && (shown.length > 2 || why)" class="reasons" role="group" aria-label="没认出来的原因">
    <button v-for="r in shown" :key="r.id" class="plain small" :aria-pressed="why === r.id" @click="why = r.id">{{ r.name }} <span class="num">{{ num(amount(r.id)) }}</span></button>
  </div>
  <GroupReview v-if="tab === 'high'" />
  <SingleReview v-else :key="tab === 'unknown' ? `unknown ${why}` : tab" :tier="tab" :why="tab === 'unknown' ? why : ''" />
</template>

<style scoped>
.tabs { display: flex; align-items: center; gap: 6px; padding: 12px 20px; }
.tabs button { padding: 5px 13px; border-radius: 7px; white-space: nowrap; }
.tabs button:hover { background: var(--hole); }
.tabs [aria-selected="true"] { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
.tabs [aria-selected="true"] span { color: inherit; font-weight: 400; }
.hint { margin-left: 10px; }
.reasons { display: flex; flex-wrap: wrap; gap: 6px; padding: 0 20px 10px; }
.reasons button { padding: 3px 11px; border: 1px solid var(--line); border-radius: 14px; white-space: nowrap; }
.reasons button:hover { border-color: var(--accent); }
.reasons [aria-pressed="true"] { border-color: var(--accent); background: var(--accent-soft); color: var(--accent); }
@media (max-width: 720px) { .tabs { padding: 10px 14px; gap: 2px; } .tabs button { padding: 5px 8px; } .hint { display: none; } .reasons { padding: 0 14px 8px; } }
</style>

<style>
/* 多了一行筛选，逐张处理时仍刚好占满一屏 */
@media (min-width: 821px) { .tabs ~ .reasons ~ .single { height: calc(100dvh - var(--bar) - 98px); } }
</style>
