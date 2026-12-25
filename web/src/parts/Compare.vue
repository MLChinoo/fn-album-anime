<script setup lang="ts">
import { computed, onUnmounted, reactive, ref, watch } from 'vue'
import { image, type DupGroup, type DupPhoto } from '../api'
import { phone, useKeys } from '../store'
import DuplicateActions from './DuplicateActions.vue'
import Likeness from './Likeness.vue'
import Modal from './Modal.vue'
import PhotoFacts from './PhotoFacts.vue'

/** 全屏并排对比一组照片，缩放和拖动同步 */
const props = defineProps<{
  group: DupGroup; start: number; removed: Set<number>; inherit: boolean; busy: boolean
  position: string; first: boolean; last: boolean
  /** 上面还有确认框，不响应按键 */
  locked: boolean
  after: () => void
}>()
const emit = defineEmits<{ close: []; move: [step: number]; toggle: [id: number]; remove: []; keep: [] }>()

// ---- 同时显示哪几张：放不下时固定建议保留的那张，其余的切换 ----
const room = computed(() => (phone.value ? 2 : 3))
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

// ---- 按键 ----
useKeys((e) => {
  if (props.locked) return
  if (e.key === 'ArrowLeft' && !props.first) emit('move', -1)
  else if (e.key === 'ArrowRight' && !props.last) emit('move', 1)
  else if (e.key === '+' || e.key === '=') all(1.5)
  else if (e.key === '-') all(1 / 1.5)
  else if (e.key === '0') reset()
  else if (/^[1-3]$/.test(e.key) && shown.value[Number(e.key) - 1]) emit('toggle', shown.value[Number(e.key) - 1].id)
  else return
  e.preventDefault()
})
onUnmounted(() => clearTimeout(timer))
</script>

<template>
  <Modal class="ef-dialog full compare" label="并排对比" autofocus tabindex="-1" :after="after" @close="emit('close')" v-slot="{ cancel }">
    <header class="night">
      <button type="button" class="ef-btn small" aria-label="缩小" :disabled="!zoomed" @click="all(1 / 1.5)">－</button>
      <button type="button" class="ef-btn small" aria-label="放大" @click="all(1.5)">＋</button>
      <button type="button" class="ef-btn small" :disabled="!views.size" @click="reset">复位</button>
      <label class="sync desk"><input v-model="together" type="checkbox" class="ef-switch" role="switch" />同步缩放</label>
      <div data-notices class="notices" />
      <button type="button" class="ef-btn small" aria-label="上一组" :disabled="first" @click="emit('move', -1)">{{ phone ? '←' : '上一组' }}</button>
      <span class="num">{{ position }}</span>
      <button type="button" class="ef-btn small" aria-label="下一组" :disabled="last" @click="emit('move', 1)">{{ phone ? '→' : '下一组' }}</button>
      <button type="button" class="ef-btn small" @click="cancel">关闭</button>
    </header>
    <div v-if="group.photos.length > room" class="turn">
      <button type="button" class="ef-btn small" :disabled="from <= 1" @click="turn(-1)">← 前一张</button>
      <span class="num">第 1 张对比第 {{ from + 1 }}{{ shown.length > 2 ? `–${from + shown.length - 1}` : '' }} 张，共 {{ group.photos.length }} 张</span>
      <button type="button" class="ef-btn small" :disabled="from >= lastFrom" @click="turn(1)">后一张 →</button>
    </div>
    <div ref="area" class="panes" :style="{ '--n': shown.length }">
      <article v-for="(p, i) in shown" :key="p.id" :class="{ out: removed.has(p.id) }">
        <div class="view" :class="{ zoomed: view(p.id).scale > 1 }" @wheel.prevent="wheel($event, p.id)" @dblclick="double($event, p.id)"
          @pointerdown="down" @pointermove="drag($event, p.id)" @pointerup="up" @pointercancel="up">
          <img :src="image(p.id, source.get(p.id) === 'ready' ? 'o' : 'm')" :alt="p.name" draggable="false"
            :style="{ transform: `translate(${view(p.id).x}px, ${view(p.id).y}px) scale(${view(p.id).scale})` }" />
          <span v-if="removed.has(p.id)" class="mark ef-in-wipe">移到回收站</span>
          <span v-if="note(p.id)" class="note">{{ note(p.id) }}</span>
        </div>
        <div class="info">
          <div class="head">
            <Likeness :photo="p" />
            <button type="button" class="ef-btn small" :class="{ danger: !removed.has(p.id) }" @click="emit('toggle', p.id)">{{ removed.has(p.id) ? '改为保留' : '移到回收站' }}</button>
            <kbd class="keys">{{ i + 1 }}</kbd>
          </div>
          <PhotoFacts :photo="p" :group="group" />
        </div>
      </article>
    </div>
    <div class="action night"><DuplicateActions :group="group" :removed="removed" :inherit="inherit" :busy="busy || !settled" @remove="emit('remove')" @keep="emit('keep')" /></div>
  </Modal>
</template>

<style scoped>
.compare { display: flex; flex-direction: column; width: 100%; height: 100dvh; max-height: none; background: var(--ef-paper); outline: 0; }
.compare > :deep(*) { animation-duration: 200ms; }
/* 打开的动画播完就撤掉裁切，否则标题栏下面的提示和撤销会被裁掉 */
.compare:not(.is-closing) > :deep(*) { animation-fill-mode: backwards; }
header { position: relative; z-index: 2; flex: none; display: flex; align-items: center; gap: 0.5rem; min-height: 3.4rem; padding: 0.4rem var(--ef-pad); }
header .ef-btn { min-width: 2.6rem; }
.sync { display: flex; align-items: center; min-height: 2.5rem; gap: 0.6rem; margin-left: 0.7rem; font-size: 0.85rem; white-space: nowrap; }
header .num { min-width: 4.5rem; text-align: center; font-size: 0.9rem; }
/* 提示放在标题栏中间，免得挡住下面的按钮 */
.notices { position: relative; flex: 1; align-self: stretch; min-width: 0; }
.notices > :deep(.toasts) { position: absolute; top: -0.4rem; left: 50%; max-width: min(26rem, calc(100vw - 2 * var(--ef-pad))); transform: translateX(-50%); }
.turn { flex: none; display: flex; align-items: center; justify-content: center; gap: 0.75rem; padding: 0.6rem var(--ef-pad) 0; font-size: 0.85rem; }
/* 图片区各占一行，信息行高度取最高的，这样几张图片区始终一样大，同步缩放才对得上 */
.panes { flex: 1; min-height: 0; display: grid; grid-template: minmax(0, 1fr) auto / repeat(var(--n), minmax(0, 1fr)); gap: 0 0.9rem; padding: 0.8rem var(--ef-pad); }
article { display: grid; grid-row: span 2; grid-template-columns: minmax(0, 1fr); grid-template-rows: subgrid; min-width: 0; min-height: 0; overflow: hidden; border: 2px solid var(--ef-rule); background: var(--ef-panel); }
article.out { border-color: var(--kill); }
.view { position: relative; overflow: hidden; background: var(--ef-chip); touch-action: none; cursor: zoom-in; user-select: none; }
.view.zoomed { cursor: grab; }
.view.zoomed:active { cursor: grabbing; }
img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.mark, .note { position: absolute; left: 0; padding: 0.3rem 0.7rem; font-size: 0.8rem; font-weight: 700; pointer-events: none; }
.mark { top: 0; background: var(--kill); color: #fff; }
.note { bottom: 0; background: #161616; color: #ededed; }
.info { display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 0.4rem; max-height: 40dvh; padding: 0.6rem 0.8rem 0.7rem; overflow-y: auto; }
.head { display: flex; align-items: center; gap: 0.6rem; }
.head .like { flex: 1; min-width: 0; }
.action { flex: none; padding-bottom: calc(0.7rem + env(safe-area-inset-bottom, 0px)); }
.action footer { flex: 1; }
@media (max-width: 1020px) { header .notices { min-width: 0; } }
@media (max-width: 719px) {
  header { gap: 0.3rem; padding-inline: 0.5rem; }
  header .ef-btn { min-width: 2.3rem; padding-inline: 0.5rem 0.7rem; }
  header .num { min-width: 3.4rem; }
  .notices { position: static; }
  .notices > :deep(.toasts) { top: 100%; right: 0; left: 0; width: auto; max-width: none; transform: none; }
  .notices > :deep(.toasts > *) { width: 100%; }
  .turn { padding-inline: 0.5rem; gap: 0.4rem; }
  .turn .num { flex: 1; font-size: 0.78rem; text-align: center; }
  .panes { gap: 0 0.5rem; padding: 0.5rem; }
  .info { padding: 0.4rem 0.6rem 0.5rem; }
}
/* 手机竖着拿时上下排 */
@media (max-width: 559px) {
  .panes { grid-template: repeat(var(--n), minmax(0, 1fr) auto) / minmax(0, 1fr); gap: 0; padding-bottom: 0; }
  article { margin-bottom: 0.5rem; }
}
/* 屏幕小时，信息排成两三行，把高度留给图片 */
@media (max-width: 719px), (max-height: 640px) {
  .info :deep(dl) { display: flex; flex-wrap: wrap; gap: 0 0.75rem; }
  .info :deep(dt) { display: none; }
  .info :deep(dd) { padding: 0; border: 0; }
  .info :deep(dd:first-of-type) { flex: 0 0 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
}
</style>
