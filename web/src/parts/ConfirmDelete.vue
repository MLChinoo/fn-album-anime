<script setup lang="ts">
import { NModal } from 'naive-ui'

/** 把照片移到飞牛回收站之前的确认 */
defineProps<{ show: boolean; title: string; busy: boolean }>()
const emit = defineEmits<{ close: []; confirm: [] }>()
</script>

<template>
  <NModal :show="show" preset="dialog" type="error" :title="title" positive-text="移到回收站" negative-text="取消"
    :positive-button-props="{ type: 'error' }" :loading="busy" :mask-closable="!busy" @positive-click="emit('confirm'), false"
    @negative-click="emit('close')" @close="emit('close')" @mask-click="emit('close')" @esc="emit('close')">
    <slot />
  </NModal>
</template>
