<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { image } from '../api'
import { taken as date } from '../store'

/** 大图查看。左右切换由外部处理，插槽放操作按钮。 */
const props = defineProps<{ id: number; name: string; taken: string; first: boolean; last: boolean }>()
const emit = defineEmits<{ close: []; move: [step: number]; toggle: [] }>()
const box = ref<HTMLDialogElement>()
onMounted(() => box.value!.showModal())

function key(e: KeyboardEvent) {
  if (e.key === 'ArrowLeft' && !props.first) emit('move', -1)
  else if (e.key === 'ArrowRight' && !props.last) emit('move', 1)
  else if (e.key === ' ') emit('toggle')
  else return
  e.preventDefault()
  e.stopPropagation()
}
</script>

<template>
  <dialog ref="box" :aria-label="name" @close="emit('close')" @keydown="key" @click.self="emit('close')">
    <img :src="image(id, 'm')" :alt="name" @click="emit('close')" />
    <footer>
      <button class="plain step" :disabled="first" aria-label="上一张" @click="emit('move', -1)">‹</button>
      <div class="grow info"><div class="name">{{ name }}</div><div class="small sub num">{{ date(taken) }}</div></div>
      <slot />
      <button class="plain step" aria-label="关闭" @click="emit('close')">×</button>
      <button class="plain step" :disabled="last" aria-label="下一张" @click="emit('move', 1)">›</button>
    </footer>
  </dialog>
</template>

<style scoped>
dialog {
  width: 100vw; height: 100dvh; max-width: none; max-height: none; border: 0; padding: 0; color: #f1f3f7; background: #0e1013;
  display: grid; grid-template-rows: minmax(0, 1fr) auto;
}
img { width: 100%; height: 100%; object-fit: contain; cursor: zoom-out; }
footer { display: flex; align-items: center; gap: 12px; padding: 10px 14px calc(10px + env(safe-area-inset-bottom)); background: #191c22; }
.name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sub { color: #a4abba; }
.step { width: 40px; height: 40px; font-size: 26px; line-height: 1; text-align: center; border-radius: 8px; }
.step:hover:not(:disabled) { background: #2b303a; }
.step:disabled { opacity: .3; cursor: default; }
</style>
