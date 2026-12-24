<script setup lang="ts">
import { NButton } from 'naive-ui'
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
    <p class="grow small" :class="moving && !(inherit && kept.length) ? 'bad' : 'muted'">
      <template v-if="moving && inherit && kept.length">保留的照片会先加入{{ moving }}。</template>
      <template v-else-if="moving">{{ moving }}里将不再有这张图。</template>
    </p>
    <NButton :disabled="busy" @click="emit('keep')">都保留</NButton>
    <NButton :type="gone.length ? 'error' : 'default'" :disabled="!gone.length || busy" @click="emit('remove')">
      {{ !gone.length ? '先选择要删的' : kept.length ? `保留 ${kept.length} 张，删除 ${gone.length} 张` : `${gone.length} 张全部删除…` }}
    </NButton>
  </footer>
</template>

<style scoped>
footer { display: flex; align-items: center; gap: 10px; }
@media (max-width: 720px) {
  footer { flex-wrap: wrap; }
  footer p { flex-basis: 100%; }
  footer p:empty { display: none; }
  footer :deep(button) { flex: 1; }
}
</style>
