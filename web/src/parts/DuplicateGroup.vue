<script setup lang="ts">
import type { DupGroup } from '../api'
import DuplicateActions from './DuplicateActions.vue'
import Likeness from './Likeness.vue'
import PhotoFacts from './PhotoFacts.vue'
import PhotoTile from './PhotoTile.vue'

defineProps<{ group: DupGroup; removed: Set<number>; inherit: boolean; busy: boolean }>()
const emit = defineEmits<{ toggle: [id: number]; zoom: [id: number]; remove: []; keep: [] }>()
</script>

<template>
  <article class="ef-panel group">
    <ul>
      <li v-for="p in group.photos" :key="p.id" :data-photo="p.id">
        <PhotoTile :id="p.id" class="whole" :label="`${p.name}，${removed.has(p.id) ? '将移到回收站' : '保留'}`" :pressed="!removed.has(p.id)" :mark="removed.has(p.id) ? '移到回收站' : ''" removing
          :zoom-label="`放大对比 ${p.name}`" @toggle="emit('toggle', p.id)" @zoom="emit('zoom', p.id)" />
        <Likeness :photo="p" />
        <PhotoFacts :photo="p" :group="group" />
      </li>
    </ul>
    <DuplicateActions :group="group" :removed="removed" :inherit="inherit" :busy="busy" @remove="emit('remove')" @keep="emit('keep')" />
  </article>
</template>

<style scoped>
.group { display: grid; grid-template-rows: 1fr auto; gap: 1rem; }
ul { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(10.5rem, 100%), 1fr)); align-content: start; gap: 1.1rem 1rem; }
li { min-width: 0; }
/* 对比时要看到完整画面 */
.whole { --tile: 1; margin-bottom: 0.5rem; }
.whole :deep(img) { object-fit: contain; object-position: center; }
.like { margin-bottom: 0.25rem; }
@media (max-width: 719px) {
  .group { padding: 0.9rem 0.8rem; }
  ul { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0.9rem 0.7rem; }
}
</style>
