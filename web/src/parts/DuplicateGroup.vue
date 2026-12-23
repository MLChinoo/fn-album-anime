<script setup lang="ts">
import { NButton } from 'naive-ui'
import { computed } from 'vue'
import type { DupGroup, DupPhoto } from '../api'
import { taken } from '../store'
import Thumb from './Thumb.vue'

const props = defineProps<{ group: DupGroup; removed: Set<number>; inherit: boolean; busy: boolean }>()
const emit = defineEmits<{ toggle: [id: number]; zoom: [id: number]; remove: []; keep: [] }>()

const kept = computed(() => props.group.photos.filter((p) => !props.removed.has(p.id)))
const gone = computed(() => props.group.photos.filter((p) => props.removed.has(p.id)))
/** 只有被删照片才有的相册 */
const moving = computed(() => {
  const have = new Set(kept.value.flatMap((p) => p.albums))
  return [...new Set(gone.value.flatMap((p) => p.albums))].filter((a) => !have.has(a)).map((a) => `「${a}」`).join('')
})
/** 向下取整到 0.1%，有差别的不显示成 100% */
const percent = (v: number, exact = false) => `${Math.min(Math.floor(v * 1000) / 10, exact ? 100 : 99.9)}%`
const likeness = (p: DupPhoto) => {
  const m = p.match
  if (!m) return '建议保留'
  if (m.kind === 'same') return `相似度 ${percent(m.score, true)}`
  if (m.overlap < 0.985) return `画面重合 ${percent(m.overlap)}，重合处 ${percent(m.score)} 相同`
  return `相似度 ${percent(m.score)}，局部不同`
}
const size = (n: number) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`)
const facts = (p: DupPhoto) => [p.width && p.height ? `${p.width}×${p.height}` : '', p.size ? size(p.size) : '', p.kind.toUpperCase(), p.live ? '动态照片' : ''].filter(Boolean).join(' · ')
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
        <p class="small num">{{ facts(p) }}</p>
        <p class="small muted cut" :title="p.name">{{ p.name }}</p>
        <p class="small muted num">{{ taken(p.taken) }}</p>
        <p class="small cut" :title="p.albums.join('、')">{{ p.albums.length ? p.albums.join('、') : '未归类' }}</p>
      </li>
    </ul>
    <footer>
      <p class="grow small" :class="moving && !(inherit && kept.length) ? 'bad' : 'muted'">
        <template v-if="moving && inherit && kept.length">保留的照片会先加入{{ moving }}。</template>
        <template v-else-if="moving">{{ moving }}里将不再有这张图。</template>
      </p>
      <NButton :disabled="busy" @click="emit('keep')">都保留</NButton>
      <NButton :type="gone.length ? 'error' : 'default'" :disabled="!gone.length || busy" @click="emit('remove')">
        {{ !gone.length ? '点图片选择要删的' : kept.length ? `保留 ${kept.length} 张，删除 ${gone.length} 张` : `${gone.length} 张全部删除…` }}
      </NButton>
    </footer>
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
.cut { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
footer { display: flex; align-items: center; gap: 10px; }
@media (max-width: 720px) {
  .group { padding: 10px; }
  ul { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
  footer { flex-wrap: wrap; }
  footer p { flex-basis: 100%; }
  footer p:empty { display: none; }
  footer :deep(button) { flex: 1; }
}
</style>
