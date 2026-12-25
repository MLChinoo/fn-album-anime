<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { Why } from '../api'
import GroupReview from '../parts/GroupReview.vue'
import SingleReview from '../parts/SingleReview.vue'
import Tabs from '../parts/Tabs.vue'
import { num, store } from '../store'

type Tab = 'high' | 'maybe' | 'unknown' | 'ignored'
const tabs: { id: Tab; name: string; hint: string }[] = [
  { id: 'high', name: '高把握', hint: '按角色分组，拿不准的移到待确认，其余一起加入' },
  { id: 'maybe', name: '待确认', hint: '不太确定，逐张选择角色' },
  { id: 'unknown', name: '未识别', hint: '范围内没认出角色的照片都在这里，一张不漏' },
  { id: 'ignored', name: '已忽略', hint: '不需要归类的照片，可以放回审核' },
]
/** 有高把握的先看高把握，没有就直接看待确认 */
const best = (): Tab => (store.summary && !store.summary.high && store.summary.maybe ? 'maybe' : 'high')
const first = best()
const tab = ref(first)
// 进入这一页时会马上刷新张数；用户还没有自己选，就按最新的重选一次
watch(() => store.summary, () => { if (tab.value === first) tab.value = best() }, { once: true })
const reasons: { id: Why | ''; name: string }[] = [
  { id: '', name: '全部' }, { id: 'other', name: '都不像' }, { id: 'real', name: '可能是实拍' }, { id: 'small', name: '人物太小' }, { id: 'failed', name: '读不出图片' },
]
const why = ref<Why | ''>('')
const amount = (w: Why | '') => (w ? store.summary?.why[w] : store.summary?.unknown) ?? 0
/** 只列出有照片的原因；正在看的那一项处理完也不突然消失 */
const shown = computed(() => reasons.filter((r) => !r.id || r.id === why.value || amount(r.id)))
</script>

<template>
  <Tabs v-model="tab" label="审核分类" :tabs="tabs" :count="(t) => store.summary?.[t] ?? 0" />
  <div v-if="tab === 'unknown' && (shown.length > 2 || why)" class="choices reasons" role="radiogroup" aria-label="没认出来的原因">
    <label v-for="r in shown" :key="r.id"><input v-model="why" type="radio" name="why" :value="r.id" />{{ r.name }}<span class="num">{{ num(amount(r.id)) }}</span></label>
  </div>
  <GroupReview v-if="tab === 'high'" @go="tab = $event" />
  <SingleReview v-else :key="tab === 'unknown' ? `unknown ${why}` : tab" :tier="tab" :why="tab === 'unknown' ? why : ''" />
</template>

<style scoped>
.reasons { padding: 0.7rem var(--ef-pad) 0; }
</style>
