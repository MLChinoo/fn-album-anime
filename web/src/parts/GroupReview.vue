<script setup lang="ts">
import { NButton, NSelect, NSpin } from 'naive-ui'
import { computed, nextTick, reactive, ref, watch } from 'vue'
import { api, type GroupPhoto } from '../api'
import { num, offerUndo, phaseText, refreshSummary, store, useKeys, useRun } from '../store'
import Lightbox from './Lightbox.vue'
import PhotoTile from './PhotoTile.vue'

const BATCH = 60
const groups = computed(() => store.summary?.groups ?? [])
const album = ref<number | null>(null)
const group = computed(() => groups.value.find((g) => g.album_id === album.value))
const photos = ref<GroupPhoto[]>([])
const loading = ref(false)
const moved = reactive(new Set<number>())
const zoom = ref<number | null>(null)
const wall = ref<HTMLElement>()
const { run, busy } = useRun()
const { run: load } = useRun()
const accepted = computed(() => photos.value.length - moved.size)

let wanted = 0
async function open(id: number) {
  const ticket = ++wanted
  album.value = id
  photos.value = []
  moved.clear()
  loading.value = true
  try {
    const list = await api<GroupPhoto[]>('GET', `/review/group/${id}?limit=${BATCH}`)
    if (ticket === wanted) photos.value = list
  } finally {
    if (ticket === wanted) loading.value = false
  }
}
const show = (id: number) => load(() => open(id))

// 没有选中的角色，或该角色已处理完时，打开列表里的下一个
watch(groups, (now, before) => {
  if (busy.value || group.value || photos.value.length) return
  const at = before?.findIndex((g) => g.album_id === album.value) ?? 0
  const next = now[Math.min(Math.max(at, 0), now.length - 1)]
  if (next) void show(next.album_id)
  else album.value = null
}, { immediate: true })

const toggle = (id: number) => { if (!moved.delete(id)) moved.add(id) }

const confirm = () => run(async () => {
  const g = group.value
  if (!g || !photos.value.length) return
  const accept = photos.value.filter((p) => !moved.has(p.id)).map((p) => p.id)
  const r = await api<{ batch: number; accepted: number; held: number; undo_seconds: number }>('POST', `/review/group/${g.album_id}`, { accept, hold: [...moved] })
  const text = [r.accepted && `${r.accepted} 张将加入「${g.name}」`, r.held && `${r.held} 张已移到待确认`].filter(Boolean).join('，') || '这些照片已经处理过了'
  offerUndo(r.batch, text, r.undo_seconds, () => void show(g.album_id))
  photos.value = []
  moved.clear()
  const at = groups.value.findIndex((x) => x.album_id === g.album_id)
  await refreshSummary()
  const left = groups.value
  const next = left.find((x) => x.album_id === g.album_id) ?? left[Math.min(at, left.length - 1)]
  if (next) await open(next.album_id)
  else album.value = null
  scrollTo({ top: 0 })
})

const zoomed = computed(() => photos.value.findIndex((p) => p.id === zoom.value))
async function closeZoom() {
  const at = zoomed.value
  zoom.value = null
  await nextTick()
  tiles()[at]?.focus()
}

// ---- 键盘 ----
const tiles = () => [...(wall.value?.querySelectorAll<HTMLElement>('.pick') ?? [])]
useKeys((e) => {
  if (zoom.value !== null) return
  if (e.key === 'Enter' && e.shiftKey) { e.preventDefault(); void confirm(); return }
  const step = { j: 1, k: -1 }[e.key.toLowerCase()]
  if (step) {
    const next = groups.value[groups.value.findIndex((g) => g.album_id === album.value) + step]
    if (next) void show(next.album_id)
    return
  }
  const all = tiles()
  const at = all.indexOf(document.activeElement as HTMLElement)
  if (e.key.toLowerCase() === 'f' && at >= 0) { zoom.value = photos.value[at].id; return }
  if (!e.key.startsWith('Arrow') || !all.length) return
  const columns = all.filter((t) => t.getBoundingClientRect().top === all[0].getBoundingClientRect().top).length
  const move = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -columns, ArrowDown: columns }[e.key]!
  e.preventDefault()
  all[at < 0 ? 0 : Math.min(Math.max(at + move, 0), all.length - 1)].focus()
})

const options = computed(() => groups.value.map((g) => ({ value: g.album_id, label: `${g.name}（${g.count}）` })))
</script>

<template>
  <div v-if="!store.summary" class="empty"><NSpin /></div>
  <div v-else-if="!groups.length && !photos.length" class="empty">
    <h2>暂时没有高把握的照片</h2>
    <p class="muted">{{ store.summary.maybe ? `还有 ${num(store.summary.maybe)} 张待确认。` : phaseText(store.tasks) + '。' }}</p>
  </div>
  <div v-else class="split">
    <aside aria-label="角色">
      <button v-for="g in groups" :key="g.album_id" class="plain" :aria-current="g.album_id === album || undefined" @click="show(g.album_id)">
        <span class="grow cut">{{ g.name }}</span><span class="num muted">{{ num(g.count) }}</span>
      </button>
    </aside>
    <section>
      <div class="bar pinned">
        <NSelect class="chooser" :value="album" :options="options" filterable @update:value="show" />
        <h1 class="title">{{ group?.name }}</h1>
        <p class="muted small grow note">
          <template v-if="photos.length">
            {{ group && group.count > photos.length ? `共 ${num(group.count)} 张，先显示最像的 ${photos.length} 张。` : '' }}拿不准或认错的，点一下移到待确认。
          </template>
        </p>
        <NButton type="primary" class="go" :disabled="!photos.length" :loading="busy" @click="confirm">
          {{ !moved.size ? `加入 ${accepted} 张` : accepted ? `加入 ${accepted} 张，移走 ${moved.size} 张` : `${moved.size} 张移到待确认` }}
        </NButton>
      </div>
      <div v-if="loading" class="empty"><NSpin /></div>
      <ul v-else ref="wall" class="wall">
        <li v-for="p in photos" :key="p.id">
          <PhotoTile :id="p.id" :label="`${p.name}，${moved.has(p.id) ? '将移到待确认' : '将加入'}`" :pressed="!moved.has(p.id)" :mark="moved.has(p.id) ? '移到待确认' : ''"
            :zoom-label="`放大 ${p.name}`" :zoom-tabindex="-1" @toggle="toggle(p.id)" @zoom="zoom = p.id">
            <span v-if="p.others" class="others small cut" :title="`同一张图还有：${p.others}`">还有 {{ p.others }}</span>
          </PhotoTile>
        </li>
      </ul>
      <p v-if="photos.length" class="keys muted small help">
        <kbd>方向键</kbd> 移动　<kbd>空格</kbd> 移到待确认 / 恢复　<kbd>F</kbd> 放大　<kbd>J</kbd> <kbd>K</kbd> 换角色　<kbd>Shift</kbd> <kbd>Enter</kbd> 提交
      </p>
    </section>
  </div>
  <Lightbox v-if="zoomed >= 0" :id="photos[zoomed].id" :name="photos[zoomed].name" :taken="photos[zoomed].taken" :first="zoomed === 0"
    :last="zoomed === photos.length - 1" @close="closeZoom" @move="zoom = photos[zoomed + $event].id" @toggle="toggle(photos[zoomed].id)">
    <!-- 大图的背景总是深色，默认的深色字看不清 -->
    <NButton size="small" v-bind="moved.has(photos[zoomed].id) ? { type: 'primary' } : { ghost: true, color: '#f1f3f7' }" @click="toggle(photos[zoomed].id)">
      {{ moved.has(photos[zoomed].id) ? '恢复' : '移到待确认' }}
    </NButton>
  </Lightbox>
</template>

<style scoped>
.split { display: grid; grid-template-columns: 210px minmax(0, 1fr); align-items: start; }
aside { position: sticky; top: var(--bar); max-height: calc(100dvh - var(--bar)); overflow-y: auto; padding: 0 8px 80px 12px; display: grid; gap: 1px; }
aside button { display: flex; gap: 8px; padding: 6px 10px; border-radius: 7px; }
aside button:hover { background: var(--hole); }
aside [aria-current] { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
section { padding: 0 20px 90px 8px; }
.bar { display: flex; align-items: center; gap: 14px; padding: 10px 0; }
.title { white-space: nowrap; }
.chooser { display: none; }
.wall { margin-top: 4px; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); }
.others { position: absolute; inset: auto 0 0; padding: 10px 42px 10px 8px; color: #fff; background: rgb(14 16 19 / .66); pointer-events: none; }
.help { margin-top: 18px; }
@media (max-width: 720px) {
  .split { display: block; }
  aside, .title { display: none; }
  .chooser { display: block; flex: 1; }
  section { padding: 0 14px 24px; }
  .bar { flex-wrap: wrap; gap: 8px 10px; }
  .note { flex-basis: 100%; order: 3; }
  .wall { grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: 6px; }
}
</style>
