<script setup lang="ts">
import { NButton, NSelect, NSpin, useMessage } from 'naive-ui'
import { computed, onMounted, ref, shallowRef, watch } from 'vue'
import { api, image, type Album, type Photo, type Why } from '../api'
import { offerUndo, phaseText, refreshSummary, remember, store, taken, useKeys, useRun } from '../store'
import Candidates from './Candidates.vue'
import ConfirmDelete from './ConfirmDelete.vue'
import NewCharacter from './NewCharacter.vue'
import PhotoFigure from './PhotoFigure.vue'
import { usePhotos } from './photoList'
import PhotoWall from './PhotoWall.vue'

const props = defineProps<{ tier: 'maybe' | 'unknown' | 'ignored'; why: Why | '' }>()
const ignored = props.tier === 'ignored'
const { items, more, loading, picked, index, photo, go, fetchMore, remove } = usePhotos(props.tier, props.why)
const { run, busy } = useRun()
// 未识别的照片多，先在图片墙上成批挑出不用管的
const wall = ref(props.tier !== 'maybe')
function openAt(i: number) { index.value = i; wall.value = false; scrollTo({ top: 0 }) }

const albums = shallowRef<Album[]>([])
const { run: load } = useRun()
const loadAlbums = () => load(async () => { albums.value = await api<Album[]>('GET', '/albums') })
const options = computed(() => albums.value.map((a) => ({ value: a.id, label: a.name })))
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
const nameOf = (id: number) => albums.value.find((a) => a.id === id)?.name
  ?? people.value.flatMap((p) => p.candidates).find((c) => c.album_id === id)?.name ?? '所选相册'
const names = computed(() => chosen.value.map((id) => `「${nameOf(id)}」`).join(''))
const notes: Record<Why, string> = {
  other: '', real: '可能是实拍照片，也可能是误判', small: '人物太小，候选仅供参考', failed: '飞牛没有给出可用的缩略图，所以没有识别',
}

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
const message = useMessage()
const putBack = (ids: number[]) => run(async () => {
  if (!ids.length) return
  const { shown } = await api<{ shown: number }>('POST', '/review/unignore', { ids })
  remove(ids)
  const hidden = ids.length - shown
  message.success(`${ids.length} 张已放回审核${hidden ? `，其中 ${hidden} 张不符合现在的扫描设置，暂时不会显示` : ''}`)
  await refreshSummary()
  if (!items.value.length) await fetchMore()
})

// ---- 没有对应的相册：输入名字，新建一个 ----
const naming = ref(false)
const unnamed = shallowRef<number[]>([]) // 关闭动画期间仍要显示，所以不随 naming 清空
const also = computed(() => (wall.value ? '' : names.value))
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

useKeys((e) => {
  if (wall.value || !photo.value || asking.value || naming.value) return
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
})
</script>

<template>
  <div v-if="!items.length" class="empty">
    <NSpin v-if="loading" />
    <template v-else>
      <h2>{{ { maybe: '没有待确认的照片', unknown: '没有未识别的照片', ignored: '没有忽略的照片' }[tier] }}</h2>
      <p class="muted">{{ ignored ? '审核时点了“忽略”的照片会放在这里' : phaseText(store.tasks) }}。</p>
    </template>
  </div>

  <PhotoWall v-else-if="wall" v-model:picked="picked" :photos="items" :more="more" :loading="loading" @open="openAt" @more="fetchMore">
    <NButton v-if="ignored" type="primary" :disabled="!picked.size" :loading="busy" @click="putBack([...picked])">放回审核</NButton>
    <template v-else>
      <NButton :disabled="!picked.size || busy" @click="name([...picked])">新建角色…</NButton>
      <NButton type="primary" :disabled="!picked.size" :loading="busy" @click="ignore([...picked])">忽略</NButton>
    </template>
  </PhotoWall>

  <section v-else-if="photo" class="single">
    <PhotoFigure :key="photo.id" :photo="photo" />
    <div class="side">
      <div class="row head">
        <NButton v-if="tier !== 'maybe'" size="small" @click="wall = true">返回图片墙</NButton>
        <div class="grow"><div class="cut">{{ photo.name }}</div><div class="muted small num">{{ taken(photo.taken) }}</div></div>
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
        <Candidates :people="people" :chosen="chosen" :limits="limits" @toggle="toggle" />
        <div class="actions">
          <NSelect v-model:value="chosen" multiple filterable clearable :options="options" placeholder="搜索已有的角色" aria-label="要加入的相册" @update:show="$event && loadAlbums()" />
          <NButton type="primary" size="large" block :disabled="!chosen.length" :loading="busy" @click="confirm">
            <span class="cut">{{ chosen.length ? `加入${names}` : '先选择角色' }}</span>
          </NButton>
          <div class="three">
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
  <ConfirmDelete :show="asking" title="删除这张照片？" :busy="busy" @close="asking = false" @confirm="recycle">
    <div v-if="target" class="ask">
      <img :src="image(target.id, 's')" alt="" />
      <div>
        <p class="cut">{{ target.name }}</p>
        <p>会移到飞牛相册的回收站，<b>30 天后飞牛会把原图从磁盘彻底删除</b>。在那之前，可以到飞牛相册的回收站里还原。</p>
        <p v-if="target.accepted.length">它已加入{{ target.accepted.map((n) => `「${n}」`).join('') }}，也会从相册里消失。</p>
      </div>
    </div>
  </ConfirmDelete>
</template>

<style scoped>
.single { display: grid; grid-template-columns: minmax(0, 1fr) 340px; gap: 20px; padding: 0 20px 20px; height: calc(100dvh - var(--bar) - 58px); min-height: 460px; }
/* 列宽固定，不被长名字撑出横向滚动条 */
.side { display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 14px; overflow-y: auto; padding: 2px 2px 0; }
.head { flex-wrap: nowrap; }
.moved { padding: 7px 12px; border-radius: 8px; background: var(--accent-soft); color: var(--accent); }
/* 人物多时候选会很长，操作按钮始终可见 */
.actions { position: sticky; bottom: 0; display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; padding: 10px 0; background: var(--bg); }
.actions :deep(.n-button__content) { min-width: 0; }
.three { display: grid; grid-template-columns: 1.3fr 1fr 1fr; gap: 10px; }
.ask { display: flex; gap: 14px; }
.ask img { width: 84px; height: 112px; flex: none; object-fit: cover; border-radius: 8px; background: var(--hole); }
.ask > div { min-width: 0; }
.ask p { margin: 0 0 8px; }
.ask .cut { font-weight: 600; }
@media (max-width: 820px) {
  .single { display: block; height: auto; padding: 0 14px 20px; }
  .side { overflow: visible; padding-bottom: 0; }
}
@media (max-width: 720px) { .actions { bottom: calc(var(--bar) + env(safe-area-inset-bottom)); gap: 8px; } }
</style>
