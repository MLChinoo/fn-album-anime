<script setup lang="ts">
import Modal from './Modal.vue'

/** 执行之前再问一次。removing：这一步会删除照片 */
defineProps<{ title: string; action: string; busy: boolean; removing?: boolean }>()
const emit = defineEmits<{ close: []; confirm: [] }>()
</script>

<template>
  <Modal v-slot="{ cancel }" class="ef-dialog ask" role="alertdialog" :label="title" :busy="busy" @close="emit('close')">
    <div class="ef-panel">
      <p class="ef-eyebrow slash">{{ removing ? 'Delete' : 'Confirm' }}</p>
      <h2>{{ title }}</h2>
      <slot />
      <div class="ef-actions">
        <button type="button" class="ef-btn" autofocus :disabled="busy" @click="cancel">取消</button>
        <button type="button" class="ef-btn" :class="removing ? 'kill' : 'go'" :aria-busy="busy || undefined" @click="emit('confirm')">{{ action }}</button>
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.ef-dialog h2 { font-size: 1.4rem; }
.ef-panel :slotted(p) { margin: 0.5rem 0 0; }
.ef-panel :slotted(b) { color: var(--ef-ink); }
</style>
