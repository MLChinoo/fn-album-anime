<script setup lang="ts">
import { NButton, NModal, NSelect, NSpin, useMessage } from 'naive-ui'
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { api, image, type Album, type Candidate, type Photo, type Why } from '../api'
import { offerUndo, phaseText, refreshSummary, remember, store, taken, typing, useRun } from '../store'
import NewCharacter from './NewCharacter.vue'
import Thumb from './Thumb.vue'

const props = defineProps<{ tier: 'maybe' | 'unknown' | 'ignored'; why: Why | '' }>()
const ignored = props.tier === 'ignored'
const PAGE = 60
const items = ref<Photo[]>([])
const more = ref(true)
const loading = ref(false)
const { run, busy } = useRun()
const { run: load } = useRun()

/** 已处理的照片会从后端列表里消失，所以偏移量就是本地剩余的数量 */
async function fetchMore() {
  if (loading.value || !more.value) return
  loading.value = true
  await load(async () => {
    const page = await api<Photo[]>('GET', `/review/photos?tier=${props.tier}&why=${props.why}&offset=${items.value.length}&limit=${PAGE}`)
    const have = new Set(items.value.map((p) => p.id))
    items.value.push(...page.filter((p) => !have.has(p.id)))
    more.value = page.length === PAGE
  })
  loading.value = false
}

const albums = shallowRef<Album[]>([])
const { run: load2 } = useRun()
const loadAlbums = () => load2(async () => { albums.value = await api<Album[]>('GET', '/albums') })
onMounted(() => { void fetchMore(); void loadAlbums() })

// ---- 图片墙：未识别的照片多，先成批挑出不用管的 ----
const wall = ref(props.tier !== 'maybe')
const picked = ref(new Set<number>())
const pick = (id: number) => { if (!picked.value.delete(id)) picked.value.add(id) }
const allPicked = computed(() => !!items.value.length && items.value.every((p) => picked.value.has(p.id)))
const pickAll = () => { picked.value = new Set(allPicked.value ? [] : items.value.map((p) => p.id)) }
function openAt(i: number) { index.value = i; wall.value = false; scrollTo({ top: 0 }) }
const sentinel = ref<HTMLElement>()
const seen = new IntersectionObserver((e) => { if (e[0].isIntersecting) void fetchMore() }, { rootMargin: '600px' })
watch(sentinel, (el) => { seen.disconnect(); if (el) seen.observe(el) })

// ---- 逐张 ----
const index = ref(0)
const photo = computed(() => items.value[index.value] as Photo | undefined)
const chosen = ref<number[]>([])
const size = ref<[number, number] | null>(null)
const broken = ref(false)
const notes: Record<Why, string> = {
  other: '', real: '可能是实拍照片，也可能是误判', small: '人物太小，候选仅供参考', failed: '飞牛没有给出可用的缩略图，所以没有识别',
}
watch(() => photo.value?.id, () => {
  // 刚被用户质疑过的，不替他选，免得顺手回车就加入了
  chosen.value = photo.value?.moved_from ? [] : [...(photo.value?.proposals ?? [])]
  size.value = null
  broken.value = false
  if (items.value.length - index.value < 10) void fetchMore()
  const next = items.value[index.value + 1]
  if (next) new Image().src = image(next.id, 'm') // 提前载入下一张
}, { immediate: true })
const go = (step: number) => { index.value = Math.min(Math.max(index.value + step, 0), Math.max(items.value.length - 1, 0)) }
const toggle = (id: number) => { chosen.value = chosen.value.includes(id) ? chosen.value.filter((x) => x !== id) : [...chosen.value, id] }

const limits = ref({ high: 0.12, maybe: 0.178 })
/** 各人物的候选依次编号，对应数字键。多人图只列出像的，避免一长串无关的名字 */
const people = computed(() => {
  let n = 0
  const all = photo.value?.people ?? []
  return all.map((p) => ({
    ...p,
    candidates: p.candidates.filter((c) => all.length === 1 || c.distance <= limits.value.maybe).map((c) => ({ ...c, key: ++n })),
  }))
})
const nameOf = (id: number) => albums.value.find((a) => a.id === id)?.name
  ?? people.value.flatMap((p) => p.candidates as Candidate[]).find((c) => c.album_id === id)?.name ?? '所选相册'
const options = computed(() => albums.value.map((a) => ({ value: a.id, label: a.name })))
onMounted(async () => { limits.value = await api<typeof limits.value>('GET', '/settings').catch(() => limits.value) })
const closeness = (d: number) => (d <= limits.value.high ? '很像' : d <= limits.value.maybe ? '有点像' : '不太像')

function remove(ids: Set<number>) {
  const before = items.value
  const at = index.value
  items.value = before.filter((p) => !ids.has(p.id))
  index.value = Math.min(at, Math.max(items.value.length - 1, 0))
  picked.value = new Set([...picked.value].filter((id) => !ids.has(id)))
  // 撤销后放回原处
  return () => {
    const gone = before.filter((p) => ids.has(p.id) && !items.value.some((x) => x.id === p.id))
    items.value.splice(Math.min(at, items.value.length), 0, ...gone)
    index.value = Math.min(at, items.value.length - 1)
  }
}
async function finish(ids: number[], undo: Parameters<typeof offerUndo>[0], text: string, seconds: number) {
  ;(document.activeElement as HTMLElement | null)?.blur() // 否则回车会再次触发刚才的按钮
  offerUndo(undo, text, seconds, remove(new Set(ids)))
  await refreshSummary()
  if (!items.value.length) await fetchMore()
}
const confirm = () => run(async () => {
  const p = photo.value
  if (!p || !chosen.value.length) return
  const names = chosen.value.map((id) => `「${nameOf(id)}」`).join('')
  const r = await api<{ batch: number; undo_seconds: number }>('POST', `/review/photos/${p.id}`, { albums: chosen.value })
  await finish([p.id], r.batch, `将加入${names}`, r.undo_seconds)
})
const ignore = (ids: number[]) => run(async () => {
  if (!ids.length) return
  const r = await api<{ batch: number }>('POST', '/review/ignore', { ids })
  await finish(ids, r.batch, `${ids.length} 张已忽略`, 30)
})

// ---- 没有对应的相册：输入名字，新建一个 ----
const naming = ref(false)
const unnamed = shallowRef<number[]>([]) // 关闭动画期间仍要显示，所以不随 naming 清空
const also = computed(() => (wall.value ? '' : chosen.value.map((id) => `「${nameOf(id)}」`).join('')))
function name(ids: number[]) {
  if (!ids.length) return
  unnamed.value = ids
  naming.value = true
  void loadAlbums()
}
const assign = (name: string, both: boolean) => run(async () => {
  const ids = unnamed.value
  if (!naming.value) return
  const r = await api<{ batch: number; count: number; new: boolean; undo_seconds: number }>('POST', '/review/assign', { ids, name, albums: both ? chosen.value : [] })
  naming.value = false
  if (r.new) remember(name)
  await finish(ids, r.batch, `${r.count > 1 ? `${r.count} 张` : ''}将加入${both ? also.value : ''}「${name}」${r.new ? '（新建）' : ''}`, r.undo_seconds)
})

// ---- 已忽略的放回审核 ----
const message = useMessage()
const putBack = (ids: number[]) => run(async () => {
  if (!ids.length) return
  const { shown } = await api<{ shown: number }>('POST', '/review/unignore', { ids })
  remove(new Set(ids))
  const hidden = ids.length - shown
  message.success(`${ids.length} 张已放回审核${hidden ? `，其中 ${hidden} 张不符合现在的扫描设置，暂时不会显示` : ''}`)
  await refreshSummary()
  if (!items.value.length) await fetchMore()
})

// ---- 删除：确认后移到飞牛相册自带的回收站 ----
const asking = ref(false)
const target = shallowRef<Photo>() // 关闭动画期间仍要显示，所以不随 asking 清空
function ask() { target.value = photo.value; asking.value = true }
const recycle = () => run(async () => {
  const p = target.value
  if (!p || !asking.value) return
  await api('POST', `/review/photos/${p.id}/recycle`)
  asking.value = false
  await finish([p.id], () => api('POST', `/review/photos/${p.id}/restore`), `${p.name} 已移到飞牛回收站`, 30)
})

function key(e: KeyboardEvent) {
  if (typing(e) || wall.value || !photo.value || asking.value || naming.value) return
  const button = e.target instanceof HTMLElement ? e.target.closest('button') : null
  const k = e.key.toLowerCase()
  if (k === 'delete') ask()
  else if (k === 'arrowright') go(1)
  else if (k === 'arrowleft') go(-1)
  else if (ignored) return
  else if (k === 'enter') {
    if (button && !button.hasAttribute('data-pick')) return // 让当前按钮自己响应
    void confirm()
  } else if (k === 'i') void ignore([photo.value.id])
  else if (k === 'u') name([photo.value.id])
  else if (/^[1-9]$/.test(k)) {
    const c = people.value.flatMap((p) => p.candidates).find((c) => c.key === Number(k))
    if (!c) return
    toggle(c.album_id)
  } else return
  e.preventDefault()
}
onMounted(() => addEventListener('keydown', key))
onUnmounted(() => { removeEventListener('keydown', key); seen.disconnect() })
</script>

<template>
  <div v-if="!items.length" class="empty">
    <NSpin v-if="loading" />
    <template v-else>
      <h2>{{ { maybe: '没有待确认的照片', unknown: '没有未识别的照片', ignored: '没有忽略的照片' }[tier] }}</h2>
      <p class="muted">{{ ignored ? '审核时点了“忽略”的照片会放在这里' : phaseText(store.tasks) }}。</p>
    </template>
  </div>

  <section v-else-if="wall" class="wallpage">
    <div class="bar">
      <NButton size="small" @click="pickAll">{{ allPicked ? '取消全选' : `选中已显示的 ${items.length} 张` }}</NButton>
      <span class="grow muted small">{{ picked.size ? `已选 ${picked.size} 张` : '点一下选中，点右下角逐张处理' }}</span>
      <NButton v-if="ignored" type="primary" :disabled="!picked.size" :loading="busy" @click="putBack([...picked])">放回审核</NButton>
      <template v-else>
        <NButton :disabled="!picked.size || busy" @click="name([...picked])">新建角色…</NButton>
        <NButton type="primary" :disabled="!picked.size" :loading="busy" @click="ignore([...picked])">忽略</NButton>
      </template>
    </div>
    <ul class="wall">
      <li v-for="(p, i) in items" :key="p.id" :class="{ on: picked.has(p.id) }">
        <button class="plain pick" :aria-pressed="picked.has(p.id)" :aria-label="p.name" @click="pick(p.id)"><Thumb :id="p.id" alt="" /></button>
        <span v-if="picked.has(p.id)" class="check" aria-hidden="true"><svg viewBox="0 0 16 16"><path d="m3.500 8.500 3 3 6-7" /></svg></span>
        <button class="plain look" :aria-label="`逐张处理，从 ${p.name} 开始`" @click="openAt(i)">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M9.500 2H14v4.500M14 2 9 7M6.500 14H2V9.500M2 14l5-5" /></svg>
        </button>
      </li>
    </ul>
    <div ref="sentinel" class="empty"><NSpin v-if="loading" size="small" /><span v-else-if="!more" class="muted small">没有更多了</span></div>
  </section>

  <section v-else-if="photo" class="single">
    <figure>
      <p v-if="broken" class="broken muted">缩略图读取失败</p>
      <img v-else :key="photo.id" :src="image(photo.id, 'm')" :alt="photo.name" @load="size = [($event.target as HTMLImageElement).naturalWidth, ($event.target as HTMLImageElement).naturalHeight]" @error="broken = true" />
      <!-- 只有一个人时不需要标出是谁，除非太小不好找 -->
      <svg v-if="size && (people.length > 1 || photo.why === 'small')" :viewBox="`0 0 ${size[0]} ${size[1]}`" aria-hidden="true">
        <g v-for="(p, i) in people" :key="i">
          <rect :x="p.bbox.x0" :y="p.bbox.y0" :width="p.bbox.x1 - p.bbox.x0" :height="p.bbox.y1 - p.bbox.y0" />
          <circle :cx="p.bbox.x0 + size[1] * .024" :cy="p.bbox.y0 + size[1] * .024" :r="size[1] * .02" />
          <text :x="p.bbox.x0 + size[1] * .024" :y="p.bbox.y0 + size[1] * .024" :font-size="size[1] * .026">{{ i + 1 }}</text>
        </g>
      </svg>
    </figure>
    <div class="side">
      <div class="row head">
        <NButton v-if="tier !== 'maybe'" size="small" @click="wall = true">返回图片墙</NButton>
        <div class="grow info"><div class="file">{{ photo.name }}</div><div class="muted small num">{{ taken(photo.taken) }}</div></div>
        <NButton size="small" :disabled="index === 0" aria-label="上一张" @click="go(-1)">‹</NButton>
        <NButton size="small" :disabled="index >= items.length - 1" aria-label="下一张" @click="go(1)">›</NButton>
      </div>
      <p v-if="photo.moved_from" class="moved small">从「{{ photo.moved_from }}」移来，请选择正确的角色</p>
      <p v-if="notes[photo.why]" class="muted small">{{ notes[photo.why] }}</p>
      <p v-if="photo.accepted.length" class="small">已确认：{{ photo.accepted.join('、') }}</p>
      <template v-if="ignored">
        <NButton type="primary" size="large" block :loading="busy" @click="putBack([photo.id])">放回审核</NButton>
        <NButton type="error" ghost block :disabled="busy" @click="ask">删除…</NButton>
        <p class="keys muted small"><kbd>Delete</kbd> 删除　<kbd>←</kbd> <kbd>→</kbd> 前后翻看</p>
      </template>
      <template v-else>
      <div v-for="(p, i) in people" :key="i" class="person">
        <h3 v-if="people.length > 1" class="small muted">人物 {{ i + 1 }}</h3>
        <button v-for="c in p.candidates" :key="c.album_id" class="plain candidate" data-pick :aria-pressed="chosen.includes(c.album_id)" @click="toggle(c.album_id)">
          <kbd class="keys">{{ c.key }}</kbd><span class="grow">{{ c.name }}</span>
          <span class="small muted" :title="`距离 ${c.distance.toFixed(3)}，越小越像`">{{ closeness(c.distance) }}</span>
        </button>
        <p v-if="!p.candidates.length" class="muted small">没有相似的角色</p>
      </div>
      <div class="actions">
      <NSelect v-model:value="chosen" multiple filterable clearable :options="options" placeholder="搜索已有的角色" aria-label="要加入的相册" @update:show="$event && loadAlbums()" />
      <NButton type="primary" size="large" block :disabled="!chosen.length" :loading="busy" @click="confirm">
        <span class="long">{{ chosen.length ? `加入${chosen.map((id) => `「${nameOf(id)}」`).join('')}` : '先选择角色' }}</span>
      </NButton>
      <div class="two">
        <NButton title="还没有这个角色的相册" :disabled="busy" @click="name([photo.id])">新建角色…</NButton>
        <NButton title="不需要归类" :disabled="busy" @click="ignore([photo.id])">忽略</NButton>
        <NButton type="error" ghost :disabled="busy" @click="ask">删除…</NButton>
      </div>
      <p class="keys muted small"><kbd>1</kbd>–<kbd>9</kbd> 选角色　<kbd>Enter</kbd> 加入　<kbd>U</kbd> 新建角色　<kbd>I</kbd> 忽略　<kbd>Delete</kbd> 删除　<kbd>←</kbd> <kbd>→</kbd> 前后翻看</p>
      </div>
      </template>
    </div>
  </section>

  <NewCharacter :show="naming" :count="unnamed.length" :albums="albums" :busy="busy" :also="also" :also-first="people.length > 1" @close="naming = false" @submit="assign" />
  <NModal :show="asking" preset="dialog" type="error" title="删除这张照片？" positive-text="移到回收站" negative-text="取消"
    :positive-button-props="{ type: 'error' }" :loading="busy" :mask-closable="!busy" @positive-click="recycle(), false"
    @negative-click="asking = false" @close="asking = false" @mask-click="asking = false" @esc="asking = false">
    <div v-if="target" class="ask">
      <img :src="image(target.id, 's')" alt="" />
      <div>
        <p class="file">{{ target.name }}</p>
        <p>会移到飞牛相册的回收站，<b>30 天后飞牛会把原图从磁盘彻底删除</b>。在那之前，可以到飞牛相册的回收站里还原。</p>
        <p v-if="target.accepted.length">它已加入{{ target.accepted.map((n) => `「${n}」`).join('') }}，也会从相册里消失。</p>
      </div>
    </div>
  </NModal>
</template>

<style scoped>
.single { display: grid; grid-template-columns: minmax(0, 1fr) 340px; gap: 20px; padding: 0 20px 20px; height: calc(100dvh - var(--bar) - 58px); min-height: 460px; }
figure { margin: 0; position: relative; min-height: 0; border-radius: 10px; overflow: hidden; background: var(--hole); }
figure img, figure svg { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.broken { position: absolute; inset: 0; margin: 0; display: grid; place-items: center; }
figure rect { fill: none; stroke: #fff; stroke-width: 2; vector-effect: non-scaling-stroke; filter: drop-shadow(0 0 1px #000); }
figure circle { fill: #14161b; stroke: #fff; stroke-width: 1.500; vector-effect: non-scaling-stroke; }
figure text { fill: #fff; font-weight: 600; text-anchor: middle; dominant-baseline: central; }
/* 列宽固定，不被长名字撑出横向滚动条 */
.side { display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 14px; overflow-y: auto; padding: 2px 2px 0; }
.head { flex-wrap: nowrap; }
.info { min-width: 0; }
.file { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.moved { padding: 7px 12px; border-radius: 8px; background: var(--accent-soft); color: var(--accent); }
.person { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
.candidate { display: flex; align-items: center; gap: 10px; padding: 9px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--panel); }
.candidate:hover { border-color: var(--accent); }
.candidate[aria-pressed="true"] { border-color: var(--accent); background: var(--accent-soft); color: var(--accent); font-weight: 600; }
/* 人物多时候选会很长，操作按钮始终可见 */
.actions { position: sticky; bottom: 0; display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; padding: 10px 0; background: var(--bg); }
.two { display: grid; grid-template-columns: 1.3fr 1fr 1fr; gap: 10px; }
.ask { display: flex; gap: 14px; }
.ask img { width: 84px; height: 112px; flex: none; object-fit: cover; border-radius: 8px; background: var(--hole); }
.ask p { margin: 0 0 8px; }
.ask > div { min-width: 0; }
.ask .file { font-weight: 600; }
.actions :deep(.n-button__content) { min-width: 0; }
.long { overflow: hidden; text-overflow: ellipsis; }
.wallpage { padding: 0 20px 60px; }
.bar { position: sticky; top: var(--bar); z-index: 10; display: flex; align-items: center; gap: 10px; padding: 8px 0; background: var(--bg); }
.wall { list-style: none; margin: 4px 0 0; padding: 0; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); }
.wall li { position: relative; aspect-ratio: 3 / 4; border-radius: 8px; overflow: hidden; background: var(--hole); }
.wall li.on, .wall li:focus-within { outline: 3px solid var(--accent); }
.pick { width: 100%; height: 100%; display: block; }
.check { position: absolute; left: 6px; top: 6px; width: 24px; height: 24px; border-radius: 12px; background: var(--accent); display: grid; place-items: center; }
.look { position: absolute; z-index: 1; bottom: 5px; right: 5px; width: 32px; height: 32px; border-radius: 7px; background: rgb(14 16 19 / .55); display: grid; place-items: center; }
.wall svg { width: 15px; fill: none; stroke: #fff; stroke-width: 1.800; stroke-linecap: round; stroke-linejoin: round; }
@media (max-width: 820px) {
  .single { display: block; height: auto; padding: 0 14px 20px; }
  figure { height: 46dvh; margin-bottom: 12px; }
  .side { overflow: visible; padding-bottom: 0; }
}
@media (max-width: 720px) {
  .actions { bottom: calc(var(--bar) + env(safe-area-inset-bottom)); gap: 8px; }
  .wallpage { padding: 0 14px 20px; }
  .bar { flex-wrap: wrap; }
  .bar .grow { order: 4; flex-basis: 100%; }
  .wall { grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: 6px; }
}
</style>
