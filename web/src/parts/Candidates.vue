<script setup lang="ts">
import { computed } from 'vue'
import type { Album, Candidate } from '../api'
import { albums } from '../store'
import Portrait from './Portrait.vue'

/** 选角色：每个人物像哪些角色，编号对应数字键；others 是从名单里另外选的 */
const props = defineProps<{ people: { candidates: (Candidate & { key: number })[] }[]; others: { id: number; name: string }[]; chosen: number[]; limits: { high: number; maybe: number } }>()
const emit = defineEmits<{ toggle: [album: number] }>()
const closeness = (d: number) => (d <= props.limits.high ? '很像' : d <= props.limits.maybe ? '有点像' : '不太像')
const albumOf = (id: number): Album | undefined => albums.value.find((a) => a.id === id)

interface Card { id: number; name: string; distance?: number; key?: number }
/** 另外选的排在最前面；只有一个人物时，和它的候选排在一起 */
const lists = computed(() => {
  const all = props.people.map((p, i) => ({ title: props.people.length > 1 ? `人物 ${i + 1}` : '', cards: p.candidates.map((c): Card => ({ id: c.album_id, ...c })) }))
  if (all.length === 1) all[0].cards.unshift(...props.others)
  else if (props.others.length || !all.length) all.unshift({ title: '', cards: [...props.others] })
  return all
})
</script>

<template>
  <div>
    <div class="top"><h3 class="ef-field">选择角色</h3><slot /></div>
    <template v-for="l in lists" :key="l.title">
      <h4 v-if="l.title" class="ef-field">{{ l.title }}</h4>
      <div class="list">
        <button v-for="c in l.cards" :key="c.id" type="button" class="candidate" data-pick :aria-pressed="chosen.includes(c.id)" @click="emit('toggle', c.id)">
          <Portrait :album="albumOf(c.id)" /><b>{{ c.name }}</b>
          <template v-if="c.distance !== undefined"><span class="like" :title="`距离 ${c.distance.toFixed(3)}，越小越像`">{{ closeness(c.distance) }}</span><kbd class="keys">{{ c.key }}</kbd></template>
          <span v-else class="off" aria-hidden="true">×</span>
        </button>
        <p v-if="!l.cards.length" class="muted">没有相似的角色</p>
      </div>
    </template>
  </div>
</template>

<style scoped>
.top { display: flex; align-items: center; gap: 0.4rem; padding-bottom: 0.4rem; border-bottom: 1px solid var(--ef-ink); }
h3 { margin-right: auto; }
h4 { margin-top: 0.7rem; }
.list { display: grid; grid-template-columns: minmax(0, 1fr); gap: 0.4rem; margin-top: 0.4rem; }
.candidate { position: relative; display: grid; grid-template-columns: 3rem minmax(0, 1fr) auto auto; align-items: center; gap: 0.75rem; padding: 0.35rem 1.1rem 0.35rem 0.35rem; background: linear-gradient(-45deg, transparent var(--ef-cut), var(--fill, var(--ef-panel)) calc(var(--ef-cut) + 0.5px)); transition: background-color 0.15s; }
.portrait { height: 3rem; }
b { line-height: 1.3; overflow-wrap: anywhere; }
.like { color: var(--ef-ink-2); font-size: 0.85rem; white-space: nowrap; }
.off { font-size: 1.4rem; line-height: 1; }
.candidate:is(:hover, :focus-visible) { --fill: var(--ef-chip); }
.candidate[aria-pressed='true'] { --fill: var(--ef-signal); color: var(--ef-on-signal); }
.candidate[aria-pressed='true'] .like { color: inherit; }
/* 手机上排成一行三个，不用往下翻 */
@media (max-width: 719px) {
  .list:has(.candidate) { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .candidate { grid-template-columns: minmax(0, 1fr); align-content: start; gap: 0.1rem; padding: 0 0 0.4rem; }
  .candidate > :not(.portrait) { padding: 0 0.5rem; }
  .portrait { height: 3.5rem; margin-bottom: 0.25rem; }
  b { font-size: 0.9rem; }
  .like { font-size: 0.75rem; }
  .candidate > .off { position: absolute; top: 0; right: 0; padding: 0.15rem 0.45rem; background: #161616; color: #ededed; }
}
/* 窄窗口里头像放在名字左边，省下的高度留给照片 */
@media (min-width: 560px) and (max-width: 719px) {
  .candidate { grid-template: 1fr 1fr / 3.4rem minmax(0, 1fr); gap: 0; padding: 0; }
  .portrait { grid-row: span 2; height: 3.4rem; margin: 0; }
  b { align-self: end; }
  b:has(+ .off) { grid-row: span 2; align-self: center; margin-right: 1.4rem; }
}
</style>
