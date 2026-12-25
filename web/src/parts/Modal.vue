<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { hosts } from '../store'

/**
 * 弹窗：按 Esc 或点外面时发出 close，由外面用 v-if 收起（外面还要包一层 Closing）。
 * after：收起之后做什么。默认把焦点还给打开它的按钮；操作完成后收起的则不还，免得顺手回车又触发一次。
 */
defineOptions({ inheritAttrs: false })
const props = defineProps<{ label: string; busy?: boolean; after?: () => void }>()
const emit = defineEmits<{ close: [] }>()
const el = ref<HTMLDialogElement>()
let host: Element
let opener: Element | null
let cancelled = false
let leaving = false
function cancel() {
  if (props.busy) return
  cancelled = true
  emit('close')
}
/** 已经关上：收起的动画播完了，或者连按 Esc 时浏览器不问就直接关掉 */
function closed() {
  if (!leaving) {
    cancelled = true
    emit('close')
  }
  if (props.after) props.after()
  else if (!cancelled && document.activeElement === opener) (opener as HTMLElement | null)?.blur()
}
onMounted(() => {
  opener = document.activeElement
  el.value!.showModal()
  hosts.push(host = el.value!.querySelector('[data-notices]') ?? el.value!)
})
onBeforeUnmount(() => {
  leaving = true
  hosts.splice(hosts.indexOf(host), 1)
})
</script>

<template>
  <dialog ref="el" v-bind="$attrs" :aria-label="label" @cancel.prevent="cancel" @click.self="cancel" @close="closed"><slot :cancel="cancel" /></dialog>
</template>
