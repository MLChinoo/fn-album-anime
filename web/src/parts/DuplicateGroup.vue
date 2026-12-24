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
  <article class="panel group">
    <ul>
      <li v-for="p in group.photos" :key="p.id" :data-photo="p.id">
        <PhotoTile :id="p.id" class="whole" :label="`${p.name}，${removed.has(p.id) ? '将移到回收站' : '保留'}`" :pressed="!removed.has(p.id)" :mark="removed.has(p.id) ? '移到回收站' : ''"
          :zoom-label="`放大对比 ${p.name}`" @toggle="emit('toggle', p.id)" @zoom="emit('zoom', p.id)" />
        <Likeness :photo="p" />
        <PhotoFacts :photo="p" :group="group" />
      </li>
    </ul>
    <DuplicateActions :group="group" :removed="removed" :inherit="inherit" :busy="busy" @remove="emit('remove')" @keep="emit('keep')" />
  </article>
</template>

<style scoped>
.group { padding: 14px; display: grid; gap: 12px; }
ul { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(190px, 1fr)); }
li { min-width: 0; }
/* 对比时要看到完整画面 */
li > .whole { aspect-ratio: 1; margin-bottom: 6px; }
.whole :deep(img) { object-fit: contain; object-position: center; }
@media (max-width: 720px) {
  .group { padding: 10px; }
  ul { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
}
</style>
