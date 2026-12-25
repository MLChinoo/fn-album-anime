<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { api, type Group, type GroupPhoto } from '../api'
import { albums, complain, moveFocus, num, offerUndo, refreshAlbums, refreshSummary, store, useKeys, useRun } from '../store'
import ActionBar from './ActionBar.vue'
import Blank from './Blank.vue'
import Closing from './Closing.vue'
import GroupStage from './GroupStage.vue'
import Lightbox from './Lightbox.vue'
import Overview from './Overview.vue'
import Portrait from './Portrait.vue'
import Roster from './Roster.vue'

const emit = defineEmits<{ go: [tab: 'maybe' | 'unknown'] }>()
const BATCH = 60
/** 页面打开后名单不再换位置，新出现的角色接在后面，免得正要点时换成了别人；撤销后回到原来的位置 */
const order = new Map<number, number>()
const rank = (id: number | null) => order.get(id!) ?? -1
const groups = computed<Group[]>(() => {
  const now = store.summary?.groups ?? []
  for (const g of now) if (!order.has(g.album_id)) order.set(g.album_id, order.size)
  return [...now].sort((a, b) => rank(a.album_id) - rank(b.album_id))
})
const album = ref<number | null>(null)
const group = computed(() => groups.value.find((g) => g.album_id === album.value))
const place = computed(() => groups.value.findIndex((g) => g.album_id === album.value))
/** 接着看谁：这个角色还有照片就是它，否则是名单里的下一个 */
const following = () => group.value ?? groups.value.find((g) => rank(g.album_id) > rank(album.value)) ?? groups.value.at(-1)
const photos = ref<GroupPhoto[]>([])
/** 照片太多，只显示了一批 */
const cut = ref(false)
/** 用户动手看了以后才识别出来的，点一下才显示：提交的只能是他看过的 */
const fresh = ref<GroupPhoto[]>([])
/** 打开以后新来、接在最后的 */
const late = new Set<number>()
const added = computed(() => photos.value.filter((p) => late.has(p.id)).length)
const loading = ref(false)
const moved = reactive(new Set<number>())
const zoom = ref<number | null>(null)
const choosing = ref(false)
const page = ref<HTMLElement>()
const { run, busy } = useRun()
const accepted = computed(() => photos.value.length - moved.size)
/** 这次打开页面后处理了多少张 */
const done = ref(0)
const albumOf = (id: number) => albums.value.find((a) => a.id === id)
onMounted(() => refreshAlbums().catch(() => {})) // 只用来显示头像

/** 每打开一批照片加一，用来判断读到的是不是最新的，也让画面切换一次 */
const round = ref(0)
/** 照片刚换过或刚添上，在这之前不接受提交，免得连点两下把没看过的也提交了 */
let settled = 0
/** 核对到了数据库的哪次改动 */
let seen: number | undefined
/** 打开这个角色以后点过、滚动过或按过键，说明用户已经动手看了 */
let touched = false
const touch = () => { touched = true }
const touches = ['pointerdown', 'wheel', 'keydown']
onMounted(() => touches.forEach((e) => addEventListener(e, touch, { capture: true, passive: true })))
onUnmounted(() => touches.forEach((e) => removeEventListener(e, touch, { capture: true })))

async function open(id: number) {
  const ticket = ++round.value
  ;[album.value, photos.value, fresh.value] = [id, [], []]
  moved.clear()
  late.clear()
  touched = false
  loading.value = true
  seen = store.summary?.changes
  try {
    const list = await api<GroupPhoto[]>('GET', `/review/group/${id}?limit=${BATCH}`)
    if (ticket === round.value) [photos.value, cut.value] = [list, list.length === BATCH]
  } finally {
    if (ticket === round.value) [loading.value, settled] = [false, performance.now() + 700]
  }
}
const show = (id: number) => { open(id).catch(complain) }

/** 核对正在看的角色：别处处理完的去掉；新识别出来的接在最后，用户已经动手看了就先放在一边 */
async function check(id: number) {
  const ticket = round.value
  const limit = photos.value.length + BATCH
  seen = store.summary?.changes
  const list = await api<GroupPhoto[]>('GET', `/review/group/${id}?limit=${limit}`)
  if (ticket !== round.value) return
  if (busy.value) { seen = undefined; return }
  const now = new Set(list.map((p) => p.id))
  // 没有读全时，分不清是处理完了还是排在后面
  const gone = list.length < limit ? photos.value.filter((p) => !now.has(p.id)) : []
  if (gone.length === photos.value.length) return open(id)
  if (gone.length) photos.value = photos.value.filter((p) => now.has(p.id))
  for (const p of gone) moved.delete(p.id)
  const have = new Set(photos.value.map((p) => p.id))
  const more = cut.value ? [] : list.filter((p) => !have.has(p.id))
  if (touched || !more.length) { fresh.value = more; return }
  const room = Math.max(0, BATCH - photos.value.length)
  cut.value = more.length > room
  add(more.slice(0, room))
}
function add(more: GroupPhoto[]) {
  settled = performance.now() + 700
  for (const p of more) late.add(p.id)
  ;[photos.value, fresh.value] = [[...photos.value, ...more], []]
}
function reveal() {
  const at = photos.value.length
  add(fresh.value)
  void nextTick(() => {
    const first = tiles()[at]
    first?.scrollIntoView({ block: 'center' })
    first?.focus({ preventScroll: true })
  })
}

/** 打开接下来的角色，全部处理完时清空 */
async function proceed() {
  const next = following()
  if (next) await open(next.album_id)
  else [album.value, photos.value, fresh.value] = [null, [], []]
}
watch(groups, () => {
  if (busy.value || loading.value) return // 几秒后还会再来
  if (!group.value || !photos.value.length) proceed().catch(complain)
  else if (store.summary?.changes !== seen) check(group.value.album_id).catch(() => { seen = undefined })
}, { immediate: true })
// 名单很长时，让当前角色始终露在外面
watch(album, () => page.value?.querySelector('.mate[aria-current]')?.scrollIntoView({ block: 'nearest' }), { flush: 'post' })

const toggle = (id: number) => { if (!moved.delete(id)) moved.add(id) }

const confirm = () => run(async () => {
  const g = group.value
  if (!g || !photos.value.length || performance.now() < settled) return
  const accept = photos.value.filter((p) => !moved.has(p.id)).map((p) => p.id)
  const r = await api<{ batch: number; accepted: number; held: number; undo_seconds: number }>('POST', `/review/group/${g.album_id}`, { accept, hold: [...moved] })
  const text = [r.accepted && `${r.accepted} 张将加入「${g.name}」`, r.held && `${r.held} 张已移到待确认`].filter(Boolean).join('，') || '这些照片已经处理过了'
  done.value += r.accepted + r.held
  offerUndo(r.batch, text, r.undo_seconds, () => { done.value -= r.accepted + r.held; show(g.album_id) })
  await refreshSummary()
  await proceed()
  scrollTo({ top: 0 })
})

const zoomed = computed(() => photos.value.findIndex((p) => p.id === zoom.value))
let last = 0 // 收起大图后，焦点回到刚看的那张
watch(zoomed, (at) => { if (at >= 0) last = at })

// ---- 键盘 ----
const tiles = () => [...(page.value?.querySelectorAll<HTMLElement>('.stage:not(.shutter-leave-active) .pick') ?? [])]
useKeys((e) => {
  if (zoom.value !== null || choosing.value) return
  if (e.key === 'Enter' && e.shiftKey) { e.preventDefault(); void confirm(); return }
  const step = { j: 1, k: -1 }[e.key.toLowerCase()]
  if (step) {
    const next = groups.value[place.value + step]
    if (next) show(next.album_id)
    return
  }
  const all = tiles()
  const at = all.indexOf(document.activeElement as HTMLElement)
  if (e.key.toLowerCase() === 'f' && at >= 0) { zoom.value = photos.value[at].id; return }
  moveFocus(e, all)
})

const choices = computed(() => groups.value.map((g) => ({ id: g.album_id, name: g.name, note: `${num(g.count)} 张`, album: albumOf(g.album_id) })))
</script>

<template>
  <Blank v-if="!store.summary" wait title="正在读取" en="Loading" />
  <Overview v-else-if="!groups.length" @go="emit('go', $event)" />
  <div v-else ref="page" class="split">
    <aside class="crew ef-panel cut-br" aria-label="角色">
      <div class="total"><span class="ef-pair"><span class="ef-eyebrow slash">Characters</span><span>角色</span></span><b>{{ groups.length }}</b></div>
      <div class="mates">
        <button v-for="(g, i) in groups" :key="g.album_id" type="button" class="mate ef-in-come" :style="{ '--i': Math.min(i, 12) }" :aria-current="g.album_id === album || undefined" @click="show(g.album_id)">
          <Portrait :album="albumOf(g.album_id)" /><span class="name">{{ g.name }}</span><span class="many">{{ num(g.count) }}</span>
        </button>
      </div>
      <div class="ef-progress"><span class="ef-field">已处理</span><span class="ef-field">{{ num(done) }} / {{ num(done + store.summary.high) }}</span><i :style="{ '--p': done / (done + store.summary.high) }" /></div>
    </aside>
    <div class="stages">
      <Transition name="shutter">
        <GroupStage v-if="group" :key="round" :group="group" :album="albumOf(group.album_id)" :photos="photos" :cut="cut" :added="added" :moved="moved" :loading="loading" :place="place + 1" :of="groups.length"
          @toggle="toggle" @zoom="zoom = $event" @choose="choosing = true" />
      </Transition>
    </div>
  </div>

  <ActionBar v-if="groups.length">
    <template #hint>
      <span><kbd>方向键</kbd>移动</span><span><kbd>空格</kbd>移到待确认 / 恢复</span><span><kbd>F</kbd>放大</span><span><kbd>J</kbd><kbd>K</kbd>换角色</span><span><kbd>Shift</kbd><kbd>Enter</kbd>提交</span>
    </template>
    <button v-if="fresh.length" type="button" class="ef-btn" title="刚识别出来的，看过以后再一起加入" :disabled="busy" @click="reveal">显示新增的 {{ fresh.length }} 张</button>
    <button type="button" class="ef-btn go" :disabled="!photos.length" :aria-busy="busy || undefined" @click="confirm">
      {{ !moved.size ? `加入 ${accepted} 张` : accepted ? `加入 ${accepted} 张，移走 ${moved.size} 张` : `${moved.size} 张移到待确认` }}
    </button>
  </ActionBar>

  <Closing><Lightbox v-if="group && zoomed >= 0" :photo="photos[zoomed]" :name="group.name" :at="zoomed + 1" :of="photos.length" :moved="moved.has(photos[zoomed].id)" :after="() => tiles()[last]?.focus()"
    @close="zoom = null" @move="zoom = photos[zoomed + $event].id" @toggle="toggle(photos[zoomed].id)" /></Closing>
  <Closing><Roster v-if="choosing" title="选择角色" :choices="choices" :chosen="album === null ? [] : [album]" @close="choosing = false" @pick="choosing = false; show($event)" /></Closing>
</template>

<style scoped>
.split { display: grid; grid-template-columns: 15.5rem minmax(0, 1fr); gap: 2.25rem; align-items: start; padding: 1rem var(--ef-pad) 2.5rem; }
.crew { position: sticky; top: 4.75rem; display: flex; flex-direction: column; max-height: calc(100dvh - 13.5rem); }
.total { display: flex; align-items: end; justify-content: space-between; padding-bottom: 0.7rem; border-bottom: 1px solid var(--ef-ink); }
.total b { font-stretch: var(--ef-wide); font-size: 1.5rem; font-weight: 800; line-height: 1; }
.mates { min-height: 0; margin: 0 -0.55rem; overflow: hidden auto; scrollbar-width: thin; }
.mate { position: relative; display: grid; grid-template-columns: 2.6rem minmax(0, 1fr) auto; gap: 0.75rem; align-items: center; width: 100%; padding: 0.4rem 1rem 0.4rem 0.55rem; border-bottom: 1px solid var(--ef-rule); transition: background-color 0.15s; }
.mate::before { content: ''; position: absolute; inset: 0 auto 0 0; width: 4px; background: var(--ef-trace); transform: scaleY(0); transform-origin: top; transition: transform 0.2s var(--ef-snap); }
.mate:not([aria-current]):is(:hover, :focus-visible) { background: var(--ef-paper); }
.mate:not([aria-current]):is(:hover, :focus-visible)::before { transform: none; }
.mate:focus-visible { outline-offset: -2px; }
.mate[aria-current] { background: linear-gradient(-45deg, transparent calc(var(--ef-cut) + 1.5px), var(--ef-signal) calc(var(--ef-cut) + 2px)); background-clip: padding-box; border-color: transparent; color: var(--ef-on-signal); }
.portrait { height: 2.6rem; }
.name { display: -webkit-box; overflow: hidden; font-weight: 700; line-height: 1.3; overflow-wrap: anywhere; -webkit-box-orient: vertical; -webkit-line-clamp: 2; }
.many { font-stretch: var(--ef-wide); font-weight: 700; font-variant-numeric: tabular-nums; }
.ef-progress { margin-top: 1.1rem; padding-right: 0.6rem; }
.stages { display: grid; grid-template-columns: minmax(0, 1fr); min-width: 0; }
.stages > * { grid-area: 1 / 1; }
/* 换角色：新的一屏斜着推进来，旧的沿同一条斜边退场 */
.shutter-enter-active { animation: ef-shutter 360ms var(--ef-mech) backwards; }
.shutter-leave-active { pointer-events: none; animation: shutter-out 360ms var(--ef-mech) both; }
@keyframes shutter-out {
  from { clip-path: polygon(0 0, 114% 0, 114% 100%, -14% 100%); }
  to { clip-path: polygon(114% 0, 114% 0, 114% 100%, 100% 100%); }
}
@media (max-width: 960px) { .split { grid-template-columns: 12.5rem minmax(0, 1fr); gap: 1.5rem; } }
@media (max-width: 719px) {
  /* 和“显示新增的”一排放不下时，另起一行，不挤掉字 */
  .action .ef-btn.go { min-width: max-content; }
  .split { display: block; padding-block: 0.9rem 1.5rem; }
  .crew { display: none; }
}
</style>
