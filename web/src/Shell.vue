<script setup lang="ts">
import { computed, defineAsyncComponent, watch } from 'vue'
import Notices from './parts/Notices.vue'
import Albums from './views/Albums.vue'
import Gate from './views/Gate.vue'
import Review from './views/Review.vue'
import { num, page, phaseText, refreshAlbums, refreshState, refreshSummary, refreshTasks, store, usePoll, type Page } from './store'

const Tasks = defineAsyncComponent(() => import('./views/Tasks.vue'))
const Duplicates = defineAsyncComponent(() => import('./views/Duplicates.vue'))
const Settings = defineAsyncComponent(() => import('./views/Settings.vue'))

/** 双马尾的角色头像，和浏览器标签页的图标 public/icon.svg 相同 */
const logo = 'M16 3C9.9 3 7.1 7.4 7.1 13V23.6C8.3 22.9 9 22.2 9.5 21.3 10.7 24.6 13 26.4 16 26.4S21.3 24.6 22.5 21.3C23 22.2 23.7 22.9 24.9 23.6V13C24.9 7.4 22.1 3 16 3ZM9.9 16.2C11.6 15 12.5 13.4 12.9 11.6 13.3 13.2 13.8 14.3 14.6 15.1 16.2 13.8 17 12.2 17.4 10.4 18 12.6 18.7 14 19.7 15.1 20 14.3 20.2 13.4 20.2 12.6 20.7 14.2 21.4 15.4 22.1 16.2V17.8C22.1 22 19.7 24.6 16 24.6S9.9 22 9.9 17.8ZM11.9 17.75a1.15 1.15 0 0 1 2.3 0v1.9a1.15 1.15 0 0 1-2.3 0ZM17.8 17.75a1.15 1.15 0 0 1 2.3 0v1.9a1.15 1.15 0 0 1-2.3 0ZM5.4 6.4C1.6 7.4 0 11.6.2 16.6.4 21.4 1.6 25.4 4 28.8 3.8 25 5.4 22.4 5.8 18.8 6.2 15 5.2 10.4 7 7ZM26.6 6.4C30.4 7.4 32 11.6 31.8 16.6 31.6 21.4 30.4 25.4 28 28.8 28.2 25 26.6 22.4 26.2 18.8 25.8 15 26.8 10.4 25 7Z'

const ready = computed(() => !!store.state?.logged_in && store.state.nas?.state !== 'none' && !!store.state.enabled_albums)
usePoll(refreshState, 15)
// 停在审核页时刷新得勤一些，刚识别完的照片几秒内就会出现
const pollReview = usePoll(async () => { if (ready.value) await Promise.all([refreshSummary(), refreshTasks()]) }, () => (page.value === 'review' ? 4 : 15))
// 出错可能是因为飞牛登录失效，立即更新连接状态
watch(() => store.tasks?.error, (e) => { if (e) void refreshState() })
watch([ready, page], () => void pollReview())
// 扫描后封面、名字和张数可能变了
watch(() => store.tasks?.last_scan, (_, before) => { if (before) refreshAlbums().catch(() => {}) })

const nav: { id: Page; name: string; en: string }[] = [
  { id: 'review', name: '审核', en: 'Review' }, { id: 'duplicates', name: '查重', en: 'Duplicates' }, { id: 'albums', name: '相册', en: 'Albums' },
  { id: 'tasks', name: '任务', en: 'Tasks' }, { id: 'settings', name: '设置', en: 'Settings' },
]
const waiting = computed(() => (store.summary ? store.summary.high + store.summary.maybe : 0))
const count = computed(() => (waiting.value > 999 ? '999+' : waiting.value))
const progress = computed(() => {
  const t = store.tasks
  if (!t) return ''
  if (t.phase === 'recognising') return `正在识别，还剩 ${num(t.photos.pending)} 张`
  if (t.phase === 'references') return `正在建立参考库，还剩 ${num(t.references_pending)} 张`
  if (t.duplicates && ['fingerprints', 'comparing'].includes(t.phase)) return `正在查重，还剩 ${num(t.duplicates.total - t.duplicates.compared - t.duplicates.failed)} 张`
  return phaseText(t)
})
</script>

<template>
  <div class="top">
    <div class="ef-tri ef-in-sweep" aria-hidden="true"><i /><i /><i /></div>
    <header v-if="ready" class="ef-cmdbar">
      <strong class="brand"><svg class="seal" viewBox="-4.5 -4.5 41 41" aria-hidden="true"><path :d="logo" /></svg>相册角色归类</strong>
      <nav aria-label="主导航" class="desk">
        <a v-for="n in nav" :key="n.id" :href="`#/${n.id}`" :aria-current="page === n.id ? 'page' : undefined">
          {{ n.name }}<small aria-hidden="true">{{ n.en }}</small>
          <span v-if="n.id === 'review' && waiting" class="count">{{ count }}</span>
        </a>
      </nav>
      <a href="#/tasks" class="util num">{{ progress }}</a>
    </header>
  </div>
  <p v-if="store.offline" class="ef-notice strip" data-flag="断线" role="alert">连不上服务，正在重试。</p>
  <template v-if="ready">
    <p v-if="store.state?.nas?.state === 'expired'" class="ef-notice strip" role="alert"><span>飞牛的登录已失效，扫描、识别和写入都已暂停。<a href="#/settings" class="link">重新登录</a></span></p>
    <p v-if="store.tasks?.writes_stopped" class="ef-notice strip" role="alert"><span>写入飞牛连续失败，已停止写入。<a href="#/tasks" class="link">查看原因</a></span></p>
    <main>
      <Review v-if="page === 'review'" />
      <Duplicates v-else-if="page === 'duplicates'" />
      <Albums v-else-if="page === 'albums'" />
      <Tasks v-else-if="page === 'tasks'" />
      <Settings v-else />
    </main>
  </template>
  <main v-else-if="store.state"><Gate /></main>

  <div class="dock">
    <div id="notices" />
    <div id="actions" />
    <nav v-if="ready" aria-label="主导航" class="ef-tabbar">
      <a v-for="n in nav" :key="n.id" :href="`#/${n.id}`" :aria-current="page === n.id ? 'page' : undefined">
        <small aria-hidden="true">{{ n.en }}</small>{{ n.name }}
        <span v-if="n.id === 'review' && waiting" class="count">{{ count }}</span>
      </a>
    </nav>
  </div>
  <Notices />
</template>

<style scoped>
.top { position: sticky; top: 0; z-index: 9; }
.ef-cmdbar { flex-wrap: nowrap; }
.brand { font-stretch: normal; letter-spacing: 0.04em; white-space: nowrap; }
.seal { fill: currentColor; fill-rule: evenodd; }
nav { flex-wrap: nowrap; }
nav a { white-space: nowrap; }
.ef-cmdbar a[aria-current] .count { background: #161616; color: #ededed; outline: 0; }
.util { min-width: 0; overflow: hidden; text-align: right; }
.util:hover { color: #ffffff; text-decoration: underline; text-underline-offset: 0.3em; }
.strip { padding-inline: var(--ef-pad); border-width: 0 0 1px; }
.strip a { white-space: nowrap; }
.ef-tabbar { display: none; }
@media (max-width: 1020px) {
  .ef-cmdbar { gap: 0.9rem; }
  .ef-cmdbar nav a { padding-inline: 0.55rem 0.75rem; }
  .ef-cmdbar nav a small { letter-spacing: 0.02em; }
}
@media (max-width: 860px) { .ef-cmdbar .brand { font-size: 0; gap: 0; } }
@media (max-width: 719px) {
  .top { position: static; }
  .ef-cmdbar { justify-content: space-between; gap: 0.75rem; }
  .ef-cmdbar .brand { gap: 0.5rem; font-size: 0.95rem; }
  .ef-cmdbar .seal { width: 2rem; height: 2rem; }
  .ef-tabbar { position: static; display: grid; }
  .ef-tabbar a { display: flex; flex-wrap: wrap; align-content: center; align-items: baseline; justify-content: center; }
  .ef-tabbar small { flex: 0 0 100%; font-size: 0.53rem; letter-spacing: 0.04em; text-align: center; }
  .ef-tabbar .count { margin-left: 0.25em; font-size: 0.72rem; font-weight: 600; font-variant-numeric: tabular-nums; }
}
@media (max-width: 379px) { .ef-tabbar { gap: 3px; padding-inline: 5px; } }
</style>
