<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import type { Photo } from '../api'
import { num, taken } from '../store'
import ActionBar from './ActionBar.vue'
import PhotoTile from './PhotoTile.vue'

/** 图片墙：成批选中照片，插槽放操作按钮。left 是还没读的张数，added 是打开以后新来、接在最后的 */
const props = defineProps<{ photos: Photo[]; left: number; added: number; loading: boolean }>()
const emit = defineEmits<{ open: [index: number]; more: [] }>()
const picked = defineModel<Set<number>>('picked', { required: true })
const pick = (id: number) => { if (!picked.value.delete(id)) picked.value.add(id) }
const allPicked = computed(() => props.photos.every((p) => picked.value.has(p.id)))
const pickAll = () => { picked.value = new Set(allPicked.value ? [] : props.photos.map((p) => p.id)) }
const label = computed(() => (picked.value.size ? `已选 ${num(picked.value.size)} 张` : `已显示 ${num(props.photos.length)} 张，${
  props.left ? `往下翻还有 ${num(props.left)} 张` : props.added ? `新增的 ${num(props.added)} 张在最后` : '还没有选中'}`))

const end = ref<HTMLElement>()
const seen = new IntersectionObserver((e) => { if (e[0].isIntersecting) emit('more') }, { rootMargin: '600px' })
onMounted(() => seen.observe(end.value!))
// 窗口很大时，载入一页后末尾仍在附近，不会再有通知；重新观察一次才能接着载入
watch([() => props.photos.length, () => props.left > 0], () => { seen.disconnect(); if (end.value) seen.observe(end.value) }, { flush: 'post' })
onUnmounted(() => seen.disconnect())
</script>

<template>
  <section class="photos">
    <p class="muted small tip">点照片可以选中，点右上角逐张处理。</p>
    <ul class="wall">
      <li v-for="(p, i) in photos" :key="p.id" :class="{ on: picked.has(p.id) }">
        <PhotoTile :id="p.id" :label="p.name" :pressed="picked.has(p.id)" :zoom-label="`逐张处理，从 ${p.name} 开始`" @toggle="pick(p.id)" @zoom="emit('open', i)">
          <span v-if="picked.has(p.id)" class="check" aria-hidden="true"><svg viewBox="0 0 16 16"><path d="m3 8.5 3.5 3.5L13 4.5" /></svg></span>
        </PhotoTile>
        <p class="cap ef-field">{{ taken(p.taken).slice(0, 10) }}</p>
      </li>
    </ul>
    <div ref="end" class="end"><div v-if="loading" class="ef-progress is-unknown" aria-label="正在载入"><i /></div><span v-else-if="!left" class="muted small">没有更多了</span></div>
    <ActionBar :label="label">
      <button type="button" class="ef-btn" @click="pickAll">{{ allPicked ? '取消全选' : `选中已显示的 ${photos.length} 张` }}</button>
      <slot />
    </ActionBar>
  </section>
</template>

<style scoped>
.photos { padding: 0.9rem var(--ef-pad) 2rem; }
.tip { margin-bottom: 0.8rem; }
.on > .tile { outline: 3px solid var(--ef-trace); }
.check { position: absolute; top: 0; left: 0; z-index: 2; display: grid; place-items: center; width: 2.1rem; height: 2.1rem; background: linear-gradient(-45deg, transparent var(--ef-cut), var(--ef-signal) calc(var(--ef-cut) + 0.5px)); color: var(--ef-on-signal); }
.check svg { width: 1.1rem; margin: -0.2rem 0 0 -0.2rem; fill: none; stroke: currentColor; stroke-width: 2.4; }
.end { display: grid; justify-items: center; min-height: 3rem; padding-top: 1.5rem; }
.ef-progress { width: 12rem; }
@media (max-width: 719px) { .photos { padding-block: 0.7rem 1rem; } .tip { margin-bottom: 0.6rem; } }
</style>
