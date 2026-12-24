<script setup lang="ts">
import Thumb from './Thumb.vue'

/** 可以点选的缩略图，右下角的按钮用来放大；mark 是盖在图上的说明，表示这张会被移走 */
defineProps<{ id: number; label: string; pressed: boolean; mark?: string; zoomLabel: string; zoomTabindex?: number }>()
const emit = defineEmits<{ toggle: []; zoom: [] }>()
</script>

<template>
  <div class="tile" :class="{ out: mark }">
    <button class="plain pick" :aria-pressed="pressed" :aria-label="label" @click="emit('toggle')">
      <Thumb :id="id" alt="" />
      <span v-if="mark" class="mark">{{ mark }}</span>
    </button>
    <button class="plain look" :aria-label="zoomLabel" :tabindex="zoomTabindex" @click="emit('zoom')">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M9.5 2H14v4.5M14 2 9 7M6.5 14H2V9.5M2 14l5-5" /></svg>
    </button>
    <slot />
  </div>
</template>

<style scoped>
.tile { position: relative; aspect-ratio: 3 / 4; border-radius: 8px; overflow: hidden; background: var(--hole); }
.tile:focus-within { outline: 2px solid var(--accent); outline-offset: 2px; }
.pick { width: 100%; height: 100%; display: block; }
.out :deep(img) { opacity: .28; filter: grayscale(1); }
.mark { position: absolute; inset: 0; display: grid; place-items: center; font-weight: 600; text-align: center; }
.look { position: absolute; z-index: 1; bottom: 5px; right: 5px; width: 32px; height: 32px; border-radius: 7px; background: rgb(14 16 19 / .55); display: grid; place-items: center; }
.look:hover { background: rgb(14 16 19 / .85); }
.look svg { width: 15px; fill: none; stroke: #fff; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
</style>
