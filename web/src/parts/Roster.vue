<script setup lang="ts">
import { computed, ref } from 'vue'
import type { Album } from '../api'
import { moveFocus, phone } from '../store'
import Modal from './Modal.vue'
import Portrait from './Portrait.vue'

/** 选角色：带头像，可以搜索。电脑上居中，手机上从底部推出。multiple 时可以选多个，选好后点“完成” */
const props = defineProps<{ title: string; choices: { id: number; name: string; note: string; album?: Album }[]; chosen: number[]; multiple?: boolean }>()
const emit = defineEmits<{ close: []; pick: [id: number] }>()
const search = ref('')
const query = computed(() => search.value.trim().toLowerCase())
const shown = computed(() => {
  const rank = (n: string) => (n.toLowerCase().startsWith(query.value) ? 0 : 1)
  return props.choices.filter((c) => c.name.toLowerCase().includes(query.value)).sort((a, b) => (query.value ? rank(a.name) - rank(b.name) : 0))
})
const cards = ref<HTMLElement>()
// 手机上先看头像，点了搜索框才弹出键盘
const touch = matchMedia('(hover: none)').matches

function keydown(e: KeyboardEvent) {
  if (e.isComposing) return
  const typing = e.target instanceof HTMLInputElement
  const all = [...(cards.value?.querySelectorAll('button') ?? [])]
  if (typing && e.key === 'Enter') {
    e.preventDefault()
    if (query.value && shown.value.length) emit('pick', shown.value[0].id)
  } else if (typing ? e.key === 'ArrowDown' : true) moveFocus(e, all)
}
</script>

<template>
  <Modal v-slot="{ cancel }" class="roster" :class="phone ? 'ef-drawer' : 'ef-dialog'" :label="title" :autofocus="touch || undefined" tabindex="-1" @close="emit('close')" @keydown="keydown">
    <div :class="phone ? 'body' : 'ef-panel'">
      <div v-if="phone" class="grab" />
      <header>
        <span class="ef-pair"><span class="ef-eyebrow slash">Characters</span><span>{{ title }}</span></span>
        <button type="button" class="ef-btn small" :class="{ go: multiple && chosen.length }" @click="cancel">{{ multiple && chosen.length ? '完成' : '关闭' }}</button>
      </header>
      <div class="ef-search"><input v-model="search" type="search" aria-label="搜索角色" placeholder="搜索角色" autocomplete="off" enterkeyhint="done" :autofocus="!touch || undefined" /></div>
      <div ref="cards" class="cards">
        <button v-for="(c, i) in shown" :key="c.id" type="button" class="card" :class="{ first: query && !i }" :aria-pressed="chosen.includes(c.id)" @click="emit('pick', c.id)">
          <Portrait :album="c.album" />
          <b>{{ c.name }}</b><span class="ef-field">{{ c.note }}</span>
        </button>
        <p v-if="!shown.length" class="none">没有名字里带“{{ search.trim() }}”的角色。</p>
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.roster.ef-dialog { width: min(58rem, calc(100% - 2 * var(--ef-pad))); overflow: hidden; }
.roster > div { display: flex; flex-direction: column; }
.roster > .ef-panel { height: min(46rem, calc(100dvh - 4rem)); }
.roster > .body { height: 85dvh; }
.roster > div > * { flex: none; }
header { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: 0.9rem; }
header .ef-pair > :last-child { font-size: 1.4rem; }
.roster > div > .cards { flex: 1; min-height: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(6.4rem, 1fr)); align-content: start; gap: 1rem 0.8rem; margin: 0.9rem -0.5rem 0; padding: 0.35rem 0.5rem 0.5rem; overflow-y: auto; scrollbar-width: thin; }
.card { min-width: 0; }
.portrait { aspect-ratio: 1; }
.card b { display: block; margin-top: 0.3rem; font-weight: 700; line-height: 1.35; overflow-wrap: anywhere; }
.card .ef-field { font-size: 0.75rem; }
.card:focus-visible { outline: 2px solid var(--ef-trace); outline-offset: 3px; }
.card:is(:hover, .first) b { text-decoration: underline 2px var(--ef-trace); text-underline-offset: 0.25em; }
.card[aria-pressed='true'] b { padding: 0 0.4rem; background: var(--ef-signal); color: var(--ef-on-signal); text-decoration: none; }
.none { grid-column: 1 / -1; color: var(--ef-ink-2); }
@media (max-width: 719px) {
  .roster .ef-search { margin-inline: var(--ef-pad); }
  .roster > div > .cards { grid-template-columns: repeat(auto-fill, minmax(5.6rem, 1fr)); margin: 0.7rem 0 0; padding-inline: var(--ef-pad); }
}
</style>
