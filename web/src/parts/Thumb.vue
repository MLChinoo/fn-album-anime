<script setup lang="ts">
import { ref } from 'vue'
import { image } from '../api'

defineProps<{ id: number; alt: string }>()
const failed = ref(false)
</script>

<template>
  <span v-if="failed" class="failed small muted">缩略图读取失败</span>
  <img v-else :src="image(id, 's')" :alt="alt" loading="lazy" decoding="async" @error="failed = true" />
</template>

<style scoped>
img { width: 100%; height: 100%; object-fit: cover; object-position: 50% 20%; display: block; }
.failed { width: 100%; height: 100%; display: grid; place-items: center; padding: 8px; text-align: center; }
</style>
