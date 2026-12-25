<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, watch } from 'vue'
import { api, image, type Photo, type Why } from '../api'
import { albums, notify, num, offerUndo, pad, phaseText, refreshAlbums, refreshSummary, remember, store, taken, useKeys, useRun } from '../store'
import ActionBar from './ActionBar.vue'
import Blank from './Blank.vue'
import Candidates from './Candidates.vue'
import Closing from './Closing.vue'
import Confirm from './Confirm.vue'
import NewCharacter from './NewCharacter.vue'
import PhotoFigure from './PhotoFigure.vue'
import { usePhotos } from './photoList'
import PhotoWall from './PhotoWall.vue'
import Roster from './Roster.vue'

const props = defineProps<{ tier: 'maybe' | 'unknown' | 'ignored'; why: Why | '' }>()
const ignored = props.tier === 'ignored'
const { items, left, added, loading, picked, index, photo, wall, go, check, fetchMore, remove } = usePhotos(props.tier, props.why)
const { run: once, busy } = useRun()
/** 被拒绝多半是照片已在别处处理过，核对一次，把它去掉 */
const run = (f: () => Promise<unknown>) => once(() => f().catch((e) => { check(0, true).catch(() => {}); throw e }))
function openAt(i: number) { index.value = i; wall.value = false; scrollTo({ top: 0 }) }
const total = computed(() => items.value.length + left.value)

const { run: load } = useRun()
const loadAlbums = () => load(refreshAlbums)
const limits = ref({ high: 0.12, maybe: 0.178 })
onMounted(async () => {
  void fetchMore()
  void loadAlbums()
  limits.value = await api<typeof limits.value>('GET', '/settings').catch(() => limits.value)
})

// ---- 选择角色 ----
const chosen = ref<number[]>([])
const toggle = (id: number) => { chosen.value = chosen.value.includes(id) ? chosen.value.filter((x) => x !== id) : [...chosen.value, id] }
watch(() => photo.value?.id, () => {
  // 刚被用户质疑过的，不替他选，免得顺手回车就加入了
  chosen.value = photo.value?.moved_from ? [] : [...(photo.value?.proposals ?? [])]
  if (items.value.length - index.value < 10) void fetchMore()
  const next = items.value[index.value + 1]
  if (next) new Image().src = image(next.id, 'm') // 提前载入下一张
}, { immediate: true })
/** 各人物的候选依次编号，对应数字键。多人图只列出像的，避免一长串无关的名字 */
const people = computed(() => {
  let n = 0
  const all = photo.value?.people ?? []
  return all.map((p) => ({
    candidates: p.candidates.filter((c) => all.length === 1 || c.distance <= limits.value.maybe).map((c) => ({ ...c, key: ++n })),
  }))
})
const candidates = computed(() => people.value.flatMap((p) => p.candidates))
const nameOf = (id: number) => albums.value.find((a) => a.id === id)?.name ?? candidates.value.find((c) => c.album_id === id)?.name ?? '所选相册'
const names = computed(() => chosen.value.map((id) => `「${nameOf(id)}」`).join(''))
/** 选了、但不在候选里的 */
const others = computed(() => chosen.value.filter((id) => !candidates.value.some((c) => c.album_id === id)).map((id) => ({ id, name: nameOf(id) })))
const notes: Record<Why, string> = {
  other: '', real: '可能是实拍照片，也可能是误判', small: '人物太小，候选仅供参考', failed: '飞牛没有给出可用的缩略图，所以没有识别',
}
const choosing = ref(false)
const choices = computed(() => albums.value.map((a) => ({ id: a.id, name: a.name, note: `${num(a.photo_count)} 张`, album: a })))
function choose() { choosing.value = true; void loadAlbums() }

// ---- 加入、忽略、放回 ----
async function finish(ids: number[], undo: Parameters<typeof offerUndo>[0], text: string, seconds: number) {
  ;(document.activeElement as HTMLElement | null)?.blur() // 否则回车会再次触发刚才的按钮
  offerUndo(undo, text, seconds, remove(ids))
  await refreshSummary()
  if (!items.value.length) await fetchMore()
}
const confirm = () => run(async () => {
  const p = photo.value
  if (!p || !chosen.value.length) return
  const text = `将加入${names.value}`
  const r = await api<{ batch: number; undo_seconds: number }>('POST', `/review/photos/${p.id}`, { albums: chosen.value })
  await finish([p.id], r.batch, text, r.undo_seconds)
})
const ignore = (ids: number[]) => run(async () => {
  if (!ids.length) return
  const r = await api<{ batch: number }>('POST', '/review/ignore', { ids })
  await finish(ids, r.batch, `${ids.length} 张已忽略`, 30)
})
const putBack = (ids: number[]) => run(async () => {
  if (!ids.length) return
  const { shown } = await api<{ shown: number }>('POST', '/review/unignore', { ids })
  remove(ids)
  const hidden = ids.length - shown
  notify(`${ids.length} 张已放回审核${hidden ? `，其中 ${hidden} 张不符合现在的扫描设置，暂时不会显示` : ''}`)
  await refreshSummary()
  if (!items.value.length) await fetchMore()
})

// ---- 没有对应的相册：输入名字，新建一个 ----
const naming = shallowRef<number[]>()
const also = computed(() => (wall.value ? '' : names.value))
function name(ids: number[]) {
  if (!ids.length) return
  naming.value = ids
  void loadAlbums()
}
const assign = (name: string, both: boolean) => run(async () => {
  const ids = naming.value
  if (!ids) return
  const r = await api<{ batch: number; count: number; new: boolean; undo_seconds: number }>('POST', '/review/assign', { ids, name, albums: both ? chosen.value : [] })
  naming.value = undefined
  if (r.new) remember(name)
  await finish(ids, r.batch, `${r.count > 1 ? `${r.count} 张` : ''}将加入${both ? also.value : ''}「${name}」${r.new ? '（新建）' : ''}`, r.undo_seconds)
})

// ---- 删除：确认后移到飞牛相册自带的回收站 ----
const asking = shallowRef<Photo>()
const ask = () => { asking.value = photo.value }
const recycle = () => run(async () => {
  const p = asking.value
  if (!p) return
  await api('POST', `/review/photos/${p.id}/recycle`)
  asking.value = undefined
  await finish([p.id], () => api('POST', `/review/photos/${p.id}/restore`), `${p.name} 已移到飞牛回收站`, 30)
})

useKeys((e) => {
  if (wall.value || !photo.value || asking.value || naming.value || choosing.value) return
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
    const c = candidates.value.find((c) => c.key === Number(k))
    if (!c) return
    toggle(c.album_id)
  } else return
  // 刚点过分类之类的按钮：之后按回车应该是加入，不是再点它一次
  if (button && !button.hasAttribute('data-pick')) button.blur()
  e.preventDefault()
})
</script>

<template>
  <Blank v-if="!items.length && loading" wait title="正在读取" en="Loading" />
  <Blank v-else-if="!items.length" :title="{ maybe: '没有待确认的照片', unknown: '没有未识别的照片', ignored: '没有忽略的照片' }[tier]" :en="{ maybe: 'To check', unknown: 'Unknown', ignored: 'Ignored' }[tier]">
    <p>{{ ignored ? '审核时点了“忽略”的照片会放在这里' : phaseText(store.tasks) }}。</p>
  </Blank>

  <PhotoWall v-else-if="wall" v-model:picked="picked" :photos="items" :left="left" :added="added" :loading="loading" @open="openAt" @more="fetchMore">
    <button v-if="ignored" type="button" class="ef-btn go" :disabled="!picked.size" :aria-busy="busy || undefined" @click="putBack([...picked])">放回审核</button>
    <template v-else>
      <button type="button" class="ef-btn" :disabled="!picked.size || busy" @click="name([...picked])">新建角色…</button>
      <button type="button" class="ef-btn go" :disabled="!picked.size" :aria-busy="busy || undefined" @click="ignore([...picked])">忽略</button>
    </template>
  </PhotoWall>

  <section v-else-if="photo" class="single">
    <PhotoFigure :key="photo.id" :photo="photo" />
    <div class="side">
      <div class="about">
        <p class="ef-eyebrow slash"><span class="desk">Photo </span>{{ pad(index + 1) }} / {{ pad(total) }}</p>
        <h2>{{ photo.name }}</h2>
        <p class="ef-field">{{ taken(photo.taken) }}</p>
        <div class="steps">
          <button v-if="tier !== 'maybe'" type="button" class="ef-btn small back" @click="wall = true">返回图片墙</button>
          <button type="button" class="ef-btn small" :disabled="index === 0" aria-label="上一张" @click="go(-1)">←</button>
          <button type="button" class="ef-btn small" :disabled="index >= items.length - 1" aria-label="下一张" @click="go(1)">→</button>
        </div>
      </div>
      <p v-if="photo.moved_from" class="ef-notice" data-flag="移来"><span>原来在「{{ photo.moved_from }}」，请选择正确的角色</span></p>
      <p v-if="notes[photo.why]" class="muted small">{{ notes[photo.why] }}</p>
      <p v-if="photo.accepted.length" class="small">已确认：{{ photo.accepted.join('、') }}</p>
      <Candidates v-if="!ignored" :people="people" :others="others" :chosen="chosen" :limits="limits" @toggle="toggle">
        <!-- 已经选了角色时，回车是提交，不再打开名单 -->
        <button type="button" class="ef-btn small" :data-pick="chosen.length ? '' : undefined" @click="choose">其他角色…</button>
        <button type="button" class="ef-btn small" title="还没有这个角色的相册" :disabled="busy" @click="name([photo.id])">新建角色…</button>
      </Candidates>
    </div>
  </section>

  <ActionBar v-if="items.length && !wall && photo">
    <template #hint>
      <template v-if="ignored"><span><kbd>Delete</kbd>删除</span><span><kbd>←</kbd><kbd>→</kbd>前后翻看</span></template>
      <template v-else><span><kbd>1–9</kbd>选角色</span><span><kbd>Enter</kbd>加入</span><span><kbd>←</kbd><kbd>→</kbd>前后翻看</span><span><kbd>U</kbd>新建角色</span><span><kbd>I</kbd>忽略</span></template>
    </template>
    <button type="button" class="ef-btn danger" :disabled="busy" @click="ask">删除…</button>
    <button v-if="ignored" type="button" class="ef-btn go" :aria-busy="busy || undefined" @click="putBack([photo.id])">放回审核</button>
    <template v-else>
      <button type="button" class="ef-btn" title="不需要归类" :disabled="busy" @click="ignore([photo.id])">忽略</button>
      <button type="button" class="ef-btn go" :disabled="!chosen.length" :aria-busy="busy || undefined" @click="confirm"><span>{{ chosen.length ? `加入${names}` : '先选择角色' }}</span></button>
    </template>
  </ActionBar>

  <Closing><Roster v-if="choosing" title="其他角色" multiple :choices="choices" :chosen="chosen" @close="choosing = false" @pick="toggle" /></Closing>
  <Closing><NewCharacter v-if="naming" :count="naming.length" :busy="busy" :also="also" :also-first="people.length > 1" @close="naming = undefined" @submit="assign" /></Closing>
  <Closing><Confirm v-if="asking" title="删除这张照片？" action="移到回收站" removing :busy="busy" @close="asking = undefined" @confirm="recycle">
    <div class="target">
      <img :src="image(asking.id, 's')" alt="" />
      <div>
        <p><b>{{ asking.name }}</b></p>
        <p>会移到飞牛相册的回收站，<b>30 天后飞牛会把原图从磁盘彻底删除</b>。在那之前，可以到飞牛相册的回收站里还原。</p>
        <p v-if="asking.accepted.length">它已加入{{ asking.accepted.map((n) => `「${n}」`).join('') }}，也会从相册里消失。</p>
      </div>
    </div>
  </Confirm></Closing>
</template>

<style scoped>
/* 刚好占满标题栏和操作条之间：自己的内容不参与计算高度，放不下的在右栏里滚动 */
.single { flex: 1 0 26rem; contain: size; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr) 23rem; gap: 1.75rem; padding: 1rem var(--ef-pad); }
/* 列宽固定，不被长名字撑出横向滚动条 */
.side { display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 0.7rem; padding-right: 0.25rem; overflow-y: auto; scrollbar-width: thin; }
.about { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 0.35rem 0.6rem; }
.about :is(h2, .ef-field) { grid-column: 1 / -1; }
.about .ef-eyebrow { white-space: nowrap; }
.steps { grid-area: 1 / 2; display: flex; gap: 0.4rem; }
h2 { font-size: 1.25rem; font-weight: 800; line-height: 1.35; overflow-wrap: anywhere; }
.ef-notice span { min-width: 0; overflow-wrap: anywhere; }
.target { display: flex; gap: 1rem; margin-top: 0.8rem; }
.target img { flex: none; width: 6rem; height: 8rem; object-fit: cover; background: var(--ef-chip); }
.target > div { min-width: 0; }
.target p { margin: 0 0 0.5rem; }
.target b { color: var(--ef-ink); overflow-wrap: anywhere; }
@media (max-width: 860px) { .single { grid-template-columns: minmax(0, 1fr) 19rem; gap: 1.25rem; } }
@media (max-width: 719px) {
  /* 图片占满剩下的高度，不用翻页就能看到候选角色 */
  .single { position: relative; display: flex; flex: 1; flex-direction: column; gap: 0.5rem; contain: none; padding-block: 0.8rem; }
  .single > figure { flex: 1 0 12.5rem; }
  .side { gap: 0.5rem; padding: 0; overflow: visible; }
  .about { grid-template-columns: auto minmax(0, 1fr) auto; gap: 0 0.7rem; }
  .about h2 { grid-area: 1 / 1 / 2 / 3; font-size: 1rem; font-stretch: 85%; }
  .about .ef-eyebrow { grid-area: 2 / 1; letter-spacing: 0.05em; }
  .about .ef-field { grid-area: 2 / 2; }
  .steps { grid-area: 1 / 3 / 3 / 4; }
  .steps .ef-btn { min-width: 2.75rem; min-height: 2.75rem; }
  .steps .back { position: absolute; top: 0.8rem; left: var(--ef-pad); --fill: #161616; color: #ededed; }
  .ef-notice { padding-block: 0.4rem; font-size: 0.85rem; }
}
</style>
