<script setup lang="ts">
import { image, type GroupPhoto } from '../api'
import { pad, taken } from '../store'
import Modal from './Modal.vue'

/** 放大查看一张待审核的照片，可以前后翻看 */
const props = defineProps<{ photo: GroupPhoto; name: string; at: number; of: number; moved: boolean; after: () => void }>()
const emit = defineEmits<{ close: []; move: [step: number]; toggle: [] }>()

function key(e: KeyboardEvent) {
  if (e.key === 'ArrowLeft' && props.at > 1) emit('move', -1)
  else if (e.key === 'ArrowRight' && props.at < props.of) emit('move', 1)
  else if (e.key === ' ') emit('toggle')
  else return
  e.preventDefault()
  e.stopPropagation()
}
</script>

<template>
  <Modal v-slot="{ cancel }" class="ef-dialog full" :label="photo.name" :after="after" @close="emit('close')" @keydown="key">
    <article class="ef-panel">
      <div class="big" :class="{ moved }" @click="cancel">
        <img :src="image(photo.id, 'm')" :alt="photo.name" />
        <span v-if="moved" class="mark ef-in-wipe">移到待确认</span>
      </div>
      <div class="info">
        <div class="line"><p class="ef-eyebrow slash">Photo {{ pad(at) }} / {{ pad(of) }}</p><button type="button" class="ef-btn small" @click="cancel">关闭</button></div>
        <h2>{{ name }}</h2>
        <ul class="ef-ledger">
          <li><span>文件名</span><b>{{ photo.name }}</b></li>
          <li><span>时间</span><b>{{ taken(photo.taken) }}</b></li>
          <li v-if="photo.others"><span>图里还有</span><b>{{ photo.others }}</b></li>
          <li><span>提交后</span><b :class="{ warn: moved }">{{ moved ? '移到待确认' : '加入相册' }}</b></li>
        </ul>
        <div class="ef-actions">
          <button type="button" class="ef-btn go" autofocus @click="emit('toggle')">{{ moved ? '恢复' : '移到待确认' }}</button>
          <button type="button" class="ef-btn" :disabled="at === 1" @click="emit('move', -1)">上一张</button>
          <button type="button" class="ef-btn" :disabled="at === of" @click="emit('move', 1)">下一张</button>
        </div>
      </div>
    </article>
  </Modal>
</template>

<style scoped>
.full { width: calc(100% - 2 * var(--ef-pad)); max-width: none; max-height: none; }
.ef-panel { display: grid; grid-template-columns: minmax(0, 1fr) 21rem; gap: 1.75rem; height: calc(100dvh - 3rem); padding: 1.25rem; }
.big { position: relative; min-height: 0; overflow: hidden; background: var(--ef-chip); cursor: zoom-out; }
.big img { display: block; width: 100%; height: 100%; object-fit: contain; }
.big.moved img { opacity: 0.55; }
.mark { position: absolute; inset: auto auto 0 0; padding: 0.4rem 0.9rem; background: var(--ef-signal); color: var(--ef-on-signal); font-weight: 700; }
.info { display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow-y: auto; }
.line { display: flex; align-items: center; justify-content: space-between; gap: 1rem; }
.info h2 { margin: 0.35rem 0 1rem; font-size: 2rem; font-weight: 900; line-height: 1.2; overflow-wrap: anywhere; }
.info b { min-width: 0; text-align: right; overflow-wrap: anywhere; }
.info li > span { flex: none; color: var(--ef-ink-2); }
.info .ef-actions { margin-top: auto; padding-top: 1rem; }
.info .ef-actions > * { flex: 1; }
.info .go { flex: 1 0 100%; padding-block: 0.75rem; }
@media (max-width: 860px) {
  .ef-panel { grid-template: minmax(0, 1fr) auto / minmax(0, 1fr); gap: 0.8rem; height: calc(100dvh - 1.5rem); padding: 0.9rem; }
  .info h2 { margin-block: 0.1rem 0.4rem; font-size: 1.4rem; }
  .ef-ledger > li { padding-block: 0.3rem; font-size: 0.85rem; }
  .info .ef-actions { margin-top: 0; padding-top: 0.7rem; }
}
@media (max-width: 719px) { .full { width: calc(100% - 1.5rem); } }
</style>
