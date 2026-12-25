<script setup lang="ts">
import { ref } from 'vue'
import { image } from '../api'

defineProps<{ id: number; alt: string }>()
const failed = ref(false)
</script>

<template>
  <span v-if="failed" class="failed">缩略图读取失败</span>
  <img v-else :src="image(id, 's')" :alt="alt" loading="lazy" decoding="async" @error="failed = true" />
</template>

<style scoped>
img { display: block; width: 100%; height: 100%; object-fit: cover; object-position: 50% 20%; }
.failed { display: grid; place-items: center; width: 100%; height: 100%; padding: 0.5rem; background: var(--ef-hatch); color: var(--ef-ink); font-size: 0.8rem; text-align: center; }
</style>
