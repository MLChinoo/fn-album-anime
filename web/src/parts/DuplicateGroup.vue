<script setup lang="ts">
import type { DupGroup } from '../api'
import { likeness } from '../store'
import DuplicateActions from './DuplicateActions.vue'
import PhotoFacts from './PhotoFacts.vue'
import Thumb from './Thumb.vue'

defineProps<{ group: DupGroup; removed: Set<number>; inherit: boolean; busy: boolean }>()
const emit = defineEmits<{ toggle: [id: number]; zoom: [id: number]; remove: []; keep: [] }>()
</script>

<template>
  <article class="panel group">
    <ul>
      <li v-for="p in group.photos" :key="p.id" :data-photo="p.id" :class="{ out: removed.has(p.id) }">
        <div class="frame">
          <button class="plain pick" :aria-pressed="!removed.has(p.id)" :aria-label="`${p.name}，${removed.has(p.id) ? '将移到回收站' : '保留'}`" @click="emit('toggle', p.id)">
            <Thumb :id="p.id" alt="" />
            <span v-if="removed.has(p.id)" class="mark">移到回收站</span>
          </button>
          <button class="plain look" :aria-label="`放大对比 ${p.name}`" @click="emit('zoom', p.id)">
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M9.500 2H14v4.500M14 2 9 7M6.500 14H2V9.500M2 14l5-5" /></svg>
          </button>
        </div>
        <p class="like small num" :class="{ best: !p.match }">{{ likeness(p) }}</p>
        <PhotoFacts :photo="p" :group="group" />
      </li>
    </ul>
    <DuplicateActions :group="group" :removed="removed" :inherit="inherit" :busy="busy" @remove="emit('remove')" @keep="emit('keep')" />
  </article>
</template>

<style scoped>
.group { padding: 14px; display: grid; gap: 12px; }
ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(190px, 1fr)); }
li { min-width: 0; }
.frame { position: relative; aspect-ratio: 1; border-radius: 8px; overflow: hidden; background: var(--hole); margin-bottom: 6px; }
.frame:focus-within { outline: 2px solid var(--accent); outline-offset: 2px; }
.pick { width: 100%; height: 100%; display: block; }
/* 对比时要看到完整画面 */
.pick :deep(img) { object-fit: contain; object-position: center; }
.out :deep(img) { opacity: .28; filter: grayscale(1); }
.mark { position: absolute; inset: 0; display: grid; place-items: center; font-weight: 600; }
.look { position: absolute; z-index: 1; bottom: 5px; right: 5px; width: 32px; height: 32px; border-radius: 7px; background: rgb(14 16 19 / .55); display: grid; place-items: center; }
.look:hover { background: rgb(14 16 19 / .85); }
.look svg { width: 15px; fill: none; stroke: #fff; stroke-width: 1.600; stroke-linecap: round; stroke-linejoin: round; }
.like { font-weight: 600; }
.best { color: var(--accent); }
@media (max-width: 720px) {
  .group { padding: 10px; }
  ul { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
}
</style>
