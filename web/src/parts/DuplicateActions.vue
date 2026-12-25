<script setup lang="ts">
import { computed } from 'vue'
import type { DupGroup } from '../api'

/** 处理一组重复照片的按钮，以及对相册归类的影响 */
const props = defineProps<{ group: DupGroup; removed: Set<number>; inherit: boolean; busy: boolean }>()
const emit = defineEmits<{ remove: []; keep: [] }>()
const kept = computed(() => props.group.photos.filter((p) => !props.removed.has(p.id)))
const gone = computed(() => props.group.photos.filter((p) => props.removed.has(p.id)))
/** 只有被删照片才有的相册 */
const moving = computed(() => {
  const have = new Set(kept.value.flatMap((p) => p.albums))
  return [...new Set(gone.value.flatMap((p) => p.albums))].filter((a) => !have.has(a)).map((a) => `「${a}」`).join('')
})
</script>

<template>
  <footer>
    <p>
      <template v-if="moving && inherit && kept.length">保留的照片会先加入{{ moving }}。</template>
      <template v-else-if="moving"><span class="flag">注意</span>{{ moving }}里将不再有这张图。</template>
    </p>
    <button type="button" class="ef-btn" :disabled="busy" @click="emit('keep')">都保留</button>
    <button type="button" class="ef-btn" :class="{ kill: gone.length }" :disabled="!gone.length || busy" @click="emit('remove')">
      {{ !gone.length ? '先选择要删的' : kept.length ? `保留 ${kept.length} 张，删除 ${gone.length} 张` : `${gone.length} 张全部删除…` }}
    </button>
  </footer>
</template>

<style scoped>
footer { display: flex; align-items: center; gap: 0.6rem; }
p { flex: 1; min-width: 0; color: var(--ef-ink-2); font-size: 0.85rem; overflow-wrap: anywhere; }
.flag { margin-right: 0.5em; padding: 0 0.4em; background: var(--ef-signal); color: var(--ef-on-signal); font-weight: 700; }
@media (max-width: 719px) {
  footer { flex-wrap: wrap; }
  p { flex-basis: 100%; }
  p:empty { display: none; }
  .ef-btn { flex: 1; }
}
</style>
