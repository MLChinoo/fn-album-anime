<script setup lang="ts">
import { NButton, NCheckbox } from 'naive-ui'
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { image, type DupGroup, type DupPhoto } from '../api'
import { likeness, typing } from '../store'
import DuplicateActions from './DuplicateActions.vue'
import PhotoFacts from './PhotoFacts.vue'

/** 全屏并排对比一组照片，缩放和拖动同步 */
const props = defineProps<{
  group: DupGroup; start: number; removed: Set<number>; inherit: boolean; busy: boolean
  position: string; first: boolean; last: boolean
  /** 上面还有确认框，不响应按键 */
  locked: boolean
}>()
const emit = defineEmits<{ close: []; move: [step: number]; toggle: [id: number]; remove: []; keep: [] }>()

// ---- 同时显示哪几张：放不下时固定建议保留的那张，其余的切换 ----
const narrow = matchMedia('(max-width: 720px)')
const room = ref(narrow.matches ? 2 : 3)
const resize = () => { room.value = narrow.matches ? 2 : 3 }
const from = ref(1)
const rest = computed(() => room.value - 1)
const lastFrom = computed(() => Math.max(1, props.group.photos.length - rest.value))
const shown = computed(() => [props.group.photos[0], ...props.group.photos.slice(from.value, from.value + rest.value)])
const turn = (step: number) => { from.value = Math.min(Math.max(from.value + step, 1), lastFrom.value) }

// ---- 缩放和位置：以图片区中心为原点，单位是屏幕像素 ----
interface View { scale: number; x: number; y: number }
const MAX = 20
const views = reactive(new Map<number, View>())
const view = (id: number) => views.get(id) ?? { scale: 1, x: 0, y: 0 }
const together = ref(true)
const zoomed = computed(() => shown.value.some((p) => view(p.id).scale > 1))
const area = ref<HTMLElement>()

/** 移动 dx、dy，并以 (px, py) 为中心缩放 factor 倍 */
function change(id: number, dx: number, dy: number, factor = 1, px = 0, py = 0) {
  const box = area.value?.querySelector('.view')
  if (!box) return
  for (const p of together.value ? shown.value : shown.value.filter((p) => p.id === id)) {
    const v = view(p.id)
    const scale = Math.min(Math.max(v.scale * factor, 1), MAX)
    const f = scale / v.scale
    const limit = (n: number, side: number) => Math.min(Math.max(n, -side * (scale - 1) / 2), side * (scale - 1) / 2)
    views.set(p.id, { scale, x: limit(px - (px - v.x) * f + dx, box.clientWidth), y: limit(py - (py - v.y) * f + dy, box.clientHeight) })
    if (scale > 1) void original(p)
  }
}
const all = (factor: number) => { for (const p of together.value ? shown.value.slice(0, 1) : shown.value) change(p.id, 0, 0, factor) }
const reset = () => views.clear()
const center = (e: { clientX: number; clientY: number }, el: Element) => {
  const b = el.getBoundingClientRect()
  return [e.clientX - b.left - b.width / 2, e.clientY - b.top - b.height / 2] as const
}
function wheel(e: WheelEvent, id: number) {
  const step = e.deltaMode === 1 ? e.deltaY * 24 : e.deltaY
  change(id, 0, 0, Math.exp(-step * 0.002), ...center(e, e.currentTarget as Element))
}
function double(e: MouseEvent, id: number) {
  if (view(id).scale > 1) return reset()
  change(id, 0, 0, 4, ...center(e, e.currentTarget as Element))
}
const fingers = new Map<number, { clientX: number; clientY: number }>()
function down(e: PointerEvent) {
  if (e.button) return
  ;(e.currentTarget as Element).setPointerCapture(e.pointerId)
  fingers.set(e.pointerId, e)
}
function drag(e: PointerEvent, id: number) {
  const old = fingers.get(e.pointerId)
  if (!old) return
  const other = [...fingers].find(([k]) => k !== e.pointerId)?.[1]
  if (other) {
    const far = (a: typeof other) => Math.hypot(a.clientX - other.clientX, a.clientY - other.clientY)
    const middle = { clientX: (e.clientX + other.clientX) / 2, clientY: (e.clientY + other.clientY) / 2 }
    change(id, (e.clientX - old.clientX) / 2, (e.clientY - old.clientY) / 2, far(e) / Math.max(far(old), 1), ...center(middle, e.currentTarget as Element))
  } else {
    change(id, e.clientX - old.clientX, e.clientY - old.clientY)
  }
  fingers.set(e.pointerId, e)
}
const up = (e: PointerEvent) => fingers.delete(e.pointerId)

const settled = ref(true)
let timer = 0

// ---- 放大后换成原图 ----
const source = reactive(new Map<number, 'loading' | 'ready' | 'failed'>())
const viewable = ['jpg', 'jpeg', 'png', 'apng', 'webp', 'gif']
async function original(p: DupPhoto) {
  if (source.has(p.id)) return
  if (!viewable.includes(p.kind)) return void source.set(p.id, 'failed')
  source.set(p.id, 'loading')
  const i = new Image()
  i.src = image(p.id, 'o')
  source.set(p.id, await i.decode().then(() => 'ready' as const, () => 'failed' as const))
}
const note = (id: number) => ({ loading: '正在载入原图…', ready: '原图', failed: '原图无法显示，这是缩略图' })[source.get(id)!] ?? ''

watch(() => props.group.photos[0].id, () => {
  views.clear()
  source.clear()
  fingers.clear()
  const at = props.group.photos.findIndex((p) => p.id === props.start)
  from.value = Math.min(Math.max(at, 1), lastFrom.value)
  // 处理完一组会自动换到下一组，按钮位置不变；稍等再响应，免得连点误删
  settled.value = false
  clearTimeout(timer)
  timer = window.setTimeout(() => { settled.value = true }, 600)
}, { immediate: true })
watch(lastFrom, () => turn(0))
// 换上来的那张与其他几张看同一处
watch(shown, (list) => {
  const v = views.get(list[0].id)
  if (!v || !together.value) return
  for (const p of list) {
    if (views.has(p.id)) continue
    views.set(p.id, { ...v })
    if (v.scale > 1) void original(p)
  }
})

// ---- 按键与焦点 ----
const root = ref<HTMLElement>()
function key(e: KeyboardEvent) {
  if (props.locked || typing(e)) return
  if (e.key === 'Escape') emit('close')
  else if (e.key === 'ArrowLeft' && !props.first) emit('move', -1)
  else if (e.key === 'ArrowRight' && !props.last) emit('move', 1)
  else if (e.key === '+' || e.key === '=') all(1.5)
  else if (e.key === '-') all(1 / 1.5)
  else if (e.key === '0') reset()
  else if (/^[1-3]$/.test(e.key) && shown.value[Number(e.key) - 1]) emit('toggle', shown.value[Number(e.key) - 1].id)
  else return
  e.preventDefault()
}
const page = document.getElementById('app')
onMounted(() => {
  narrow.addEventListener('change', resize)
  addEventListener('keydown', key)
  document.documentElement.style.overflow = 'hidden'
  if (page) page.inert = true
  root.value?.focus()
})
onUnmounted(() => {
  clearTimeout(timer)
  narrow.removeEventListener('change', resize)
  removeEventListener('keydown', key)
  document.documentElement.style.overflow = ''
  if (page) page.inert = false
})
</script>

<template>
  <Teleport to="body">
    <section ref="root" class="compare" role="dialog" aria-modal="true" aria-label="并排对比" tabindex="-1">
      <header>
        <div class="row tools">
          <NButton size="small" aria-label="缩小" :disabled="!zoomed" @click="all(1 / 1.5)">－</NButton>
          <NButton size="small" aria-label="放大" @click="all(1.5)">＋</NButton>
          <NButton size="small" :disabled="!views.size" @click="reset">复位</NButton>
          <NCheckbox v-model:checked="together" class="sync">同步缩放</NCheckbox>
        </div>
        <span class="grow" />
        <NButton size="small" :disabled="first" @click="emit('move', -1)">上一组</NButton>
        <span class="small muted num">{{ position }}</span>
        <NButton size="small" :disabled="last" @click="emit('move', 1)">下一组</NButton>
        <NButton size="small" aria-label="关闭" @click="emit('close')">×</NButton>
      </header>
      <div v-if="group.photos.length > room" class="turn small">
        <NButton size="tiny" :disabled="from <= 1" @click="turn(-1)">‹ 前一张</NButton>
        <span class="num">第 1 张对比第 {{ from + 1 }}{{ shown.length > 2 ? `–${from + shown.length - 1}` : '' }} 张，共 {{ group.photos.length }} 张</span>
        <NButton size="tiny" :disabled="from >= lastFrom" @click="turn(1)">后一张 ›</NButton>
      </div>
      <div ref="area" class="panes" :style="{ '--n': shown.length }">
        <article v-for="(p, i) in shown" :key="p.id" :class="{ out: removed.has(p.id) }">
          <div class="view" :class="{ zoomed: view(p.id).scale > 1 }" @wheel.prevent="wheel($event, p.id)" @dblclick="double($event, p.id)"
            @pointerdown="down" @pointermove="drag($event, p.id)" @pointerup="up" @pointercancel="up">
            <img :src="image(p.id, source.get(p.id) === 'ready' ? 'o' : 'm')" :alt="p.name" draggable="false"
              :style="{ transform: `translate(${view(p.id).x}px, ${view(p.id).y}px) scale(${view(p.id).scale})` }" />
            <span v-if="removed.has(p.id)" class="mark small">将移到回收站</span>
            <span v-if="note(p.id)" class="note small">{{ note(p.id) }}</span>
          </div>
          <div class="info">
            <div class="row head">
              <p class="grow small num like" :class="{ best: !p.match }">{{ likeness(p) }}</p>
              <NButton size="small" :type="removed.has(p.id) ? 'default' : 'error'" :ghost="!removed.has(p.id)" @click="emit('toggle', p.id)">
                {{ removed.has(p.id) ? '改为保留' : '移到回收站' }}
              </NButton>
              <kbd class="keys">{{ i + 1 }}</kbd>
            </div>
            <PhotoFacts :photo="p" :group="group" />
          </div>
        </article>
      </div>
      <DuplicateActions class="end" :group="group" :removed="removed" :inherit="inherit" :busy="busy || !settled" @remove="emit('remove')" @keep="emit('keep')" />
    </section>
  </Teleport>
</template>

<style scoped>
.compare { position: fixed; inset: 0; z-index: 30; display: flex; flex-direction: column; background: var(--bg); outline: 0; }
header { display: flex; align-items: center; gap: 10px; height: var(--bar); padding: 0 14px; border-bottom: 1px solid var(--line); background: var(--panel); flex: none; }
.tools { flex-wrap: nowrap; gap: 6px; }
.sync { margin-left: 6px; white-space: nowrap; }
.turn { display: flex; justify-content: center; align-items: center; gap: 10px; padding: 6px 14px 0; }
/* 图片区各占一行，信息行高度取最高的，这样几张图片区始终一样大，同步缩放才对得上 */
.panes { flex: 1; min-height: 0; display: grid; grid-template: minmax(0, 1fr) auto / repeat(var(--n), minmax(0, 1fr)); gap: 0 10px; padding: 10px 14px; }
article { min-width: 0; min-height: 0; display: grid; grid-row: span 2; grid-template-columns: minmax(0, 1fr); grid-template-rows: subgrid; border: 2px solid var(--line); border-radius: 10px; overflow: hidden; background: var(--panel); }
article.out { border-color: var(--bad); }
.view { position: relative; overflow: hidden; background: var(--hole); touch-action: none; cursor: zoom-in; user-select: none; }
.view.zoomed { cursor: grab; }
.view.zoomed:active { cursor: grabbing; }
img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.mark, .note { position: absolute; padding: 2px 9px; border-radius: 6px; color: #fff; background: rgb(14 16 19 / .72); pointer-events: none; }
.mark { top: 8px; left: 8px; background: #b52f37; font-weight: 600; }
.note { bottom: 8px; left: 8px; }
.info { padding: 8px 12px 10px; display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 4px; max-height: 40dvh; overflow-y: auto; }
.head { flex-wrap: nowrap; }
.like { font-weight: 600; }
.best { color: var(--accent); }
.end { flex: none; padding: 10px 14px calc(10px + env(safe-area-inset-bottom)); border-top: 1px solid var(--line); background: var(--panel); }
@media (max-width: 720px) {
  header { padding: 0 8px; gap: 6px; }
  .sync { display: none; }
  .panes { grid-template: repeat(var(--n), minmax(0, 1fr) auto) / minmax(0, 1fr); padding: 8px 8px 0; gap: 0; }
  article { margin-bottom: 8px; }
  .info { padding: 6px 10px 8px; }
  .turn .num { flex: 1; text-align: center; }
  /* 信息排成两三行，把高度留给图片 */
  .info :deep(dl) { display: flex; flex-wrap: wrap; gap: 0 12px; }
  .info :deep(dt) { display: none; }
  .info :deep(dd:first-of-type) { flex: 0 0 100%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
}
</style>
