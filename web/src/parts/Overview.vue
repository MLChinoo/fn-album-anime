<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { api, type Settings, type Write } from '../api'
import { albums, num, phaseText, store, time, useRun } from '../store'
import ActionBar from './ActionBar.vue'
import Hero from './Hero.vue'
import Portrait from './Portrait.vue'
import Thumb from './Thumb.vue'

/** 没有高把握的照片时显示：最近加入了哪些，下次什么时候检查 */
const emit = defineEmits<{ go: [tab: 'maybe' | 'unknown'] }>()
const recent = ref<Write[]>([])
const hours = ref(0)
const { run } = useRun()
const load = () => run(async () => {
  const [writes, settings] = await Promise.all([api<Write[]>('GET', '/writes?limit=100'), api<Settings>('GET', '/settings')])
  hours.value = settings.scan_hours
  // 一张照片可能加入了几个相册
  const seen = new Set<number>()
  recent.value = writes.filter((w) => w.state === 'done' && w.album && !seen.has(w.photo_id) && seen.add(w.photo_id)).slice(0, 12)
})
onMounted(load)
// 刚确认的照片要过一会儿才写入，写好后也显示出来
watch(() => store.tasks?.writes_queued, (_, before) => { if (before) void load() })
/** 大图是最近加入的那个角色 */
const star = computed(() => recent.value.map((w) => albums.value.find((a) => a.name === w.album)).find((a) => a?.cover))
const summary = computed(() => store.summary!)
const left = computed(() => summary.value.maybe + summary.value.unknown)
const idle = computed(() => store.tasks?.phase === 'idle')
const title = computed(() => (left.value ? '高把握的已处理完' : idle.value ? '全部处理完了' : '暂时没有照片'))
</script>

<template>
  <section class="overview">
    <Hero :title="title" en="Overview">
      <p v-if="store.tasks" class="lead">
        {{ summary.maybe ? `还有 ${num(summary.maybe)} 张不太确定，需要逐张选择角色。` : summary.unknown ? `还有 ${num(summary.unknown)} 张没有认出来。` : idle ? '有新照片时会自动识别，再放到这里等你确认。' : `${phaseText(store.tasks)}。` }}
      </p>
      <div class="ef-figs">
        <div><b>{{ num(store.state!.enabled_albums!) }}</b><span>个角色</span></div>
        <div :class="{ 'is-alert': left }"><b>{{ num(left) }}</b><span>待处理</span></div>
        <div><b>{{ num(summary.ignored) }}</b><span>已忽略</span></div>
      </div>
      <ul v-if="store.tasks?.last_sync" class="ef-facts ef-field">
        <li>上次检查 {{ time(store.tasks.last_sync) }}</li>
        <li v-if="hours">下次检查 {{ time(store.tasks.last_sync + hours * 3600) }}</li>
      </ul>
      <template #picture><Portrait :album="star" size="m" /></template>
      <template v-if="star" #plate>最近加入「{{ star.name }}」</template>
    </Hero>

    <template v-if="recent.length">
      <h2 class="ef-bar-title">最近加入</h2>
      <ul class="wall">
        <li v-for="w in recent" :key="w.id">
          <span class="pic"><Thumb :id="w.photo_id" alt="" /></span>
          <p class="cap"><b>{{ w.album }}</b><span class="ef-field">{{ time(w.at).split(' ')[0] }}</span></p>
        </li>
      </ul>
      <p class="all"><a href="#/tasks" class="link">查看全部写入记录</a></p>
    </template>
    <ActionBar v-if="left" :label="store.tasks ? phaseText(store.tasks) : ''">
      <button type="button" class="ef-btn go" @click="emit('go', summary.maybe ? 'maybe' : 'unknown')">查看{{ summary.maybe ? `待确认的 ${num(summary.maybe)}` : `未识别的 ${num(summary.unknown)}` }} 张</button>
    </ActionBar>
  </section>
</template>

<style scoped>
.overview { container: stage / inline-size; padding: 1.25rem var(--ef-pad) 3rem; }
.lead { margin: -0.4rem 0 1.1rem; color: var(--ef-ink-2); font-size: 1rem; }
.ef-facts { margin-top: 1rem; }
.portrait { --head: 0.95; background: var(--ef-hatch); }
.ef-bar-title { margin: 2rem 0 1rem; }
/* 最多 12 张，列数总能让每排都满 */
.wall { grid-template-columns: repeat(6, minmax(0, 1fr)); }
@media (min-width: 1500px) { .wall { grid-template-columns: repeat(12, minmax(0, 1fr)); } }
.pic { display: block; aspect-ratio: 3 / 4; overflow: hidden; background: var(--ef-chip); }
.cap { justify-content: space-between; font-size: 0.85rem; }
.cap b { overflow: hidden; text-overflow: ellipsis; }
.cap .ef-field { font-size: 0.75rem; }
.all { margin-top: 1.4rem; }
@media (max-width: 719px) {
  .wall { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .overview { padding-block: 0.9rem 1.5rem; }
  .lead { margin: 0 0 0.6rem; font-size: 0.9rem; }
  .ef-figs { gap: 0.4rem; }
  .ef-figs b { font-size: 1.5rem; }
  .ef-figs span { font-size: 0.75rem; white-space: nowrap; }
  .ef-facts { margin-top: 0.6rem; }
  .ef-bar-title { margin: 1.2rem 0 0.7rem; }
  .cap { display: block; }
  .cap b { display: block; }
}
@media (min-width: 560px) and (max-width: 719px) { .wall { grid-template-columns: repeat(4, minmax(0, 1fr)); } }
</style>
