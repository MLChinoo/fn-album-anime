<script setup lang="ts">
/** 底部操作条：每页的主要按钮都在这里。hint 放按键说明，触屏设备上不显示 */
defineProps<{ label?: string }>()
</script>

<template>
  <Teleport defer to="#actions">
    <footer class="action night">
      <p v-if="$slots.hint" class="keys"><slot name="hint" /></p>
      <p v-if="$slots.note || label" class="note"><slot name="note">{{ label }}</slot></p>
      <div class="acts"><slot /></div>
    </footer>
  </Teleport>
</template>
