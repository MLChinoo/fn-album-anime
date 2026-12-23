<script setup lang="ts">
import { computed, defineAsyncComponent, watch } from 'vue'
import Albums from './views/Albums.vue'
import Gate from './views/Gate.vue'
import UndoBar from './parts/UndoBar.vue'
import Review from './views/Review.vue'
import { num, page, phaseText, refreshState, refreshSummary, refreshTasks, store, usePoll, type Page } from './store'

const Tasks = defineAsyncComponent(() => import('./views/Tasks.vue'))
const Duplicates = defineAsyncComponent(() => import('./views/Duplicates.vue'))
const Settings = defineAsyncComponent(() => import('./views/Settings.vue'))

const ready = computed(() => !!store.state?.logged_in && store.state.nas?.state !== 'none' && !!store.state.enabled_albums)
usePoll(refreshState, 15)
const pollReview = usePoll(async () => { if (ready.value) await Promise.all([refreshSummary(), refreshTasks()]) }, 15)
// 出错可能是因为飞牛登录失效，立即更新连接状态
watch(() => store.tasks?.error, (e) => { if (e) void refreshState() })
watch(ready, (on) => { if (on) void pollReview() })

const nav: { id: Page; name: string }[] = [
  { id: 'review', name: '审核' }, { id: 'duplicates', name: '查重' }, { id: 'albums', name: '相册' }, { id: 'tasks', name: '任务' }, { id: 'settings', name: '设置' },
]
const waiting = computed(() => (store.summary ? store.summary.high + store.summary.maybe : 0))
const progress = computed(() => {
  const t = store.tasks
  if (!t) return ''
  if (t.phase === 'scanning') return `正在识别，还剩 ${num(t.pending)} 张`
  if (t.phase === 'references') return `正在建立参考库，还剩 ${num(t.references_pending)} 张`
  if (t.duplicates && ['fingerprints', 'comparing'].includes(t.phase)) return `正在查重，还剩 ${num(t.duplicates.total - t.duplicates.compared - t.duplicates.failed)} 张`
  return phaseText(t)
})
</script>

<template>
  <div v-if="store.offline" class="banner" role="alert">连不上服务，正在重试。</div>
  <template v-if="ready">
    <header class="top">
      <strong class="brand">相册角色归类</strong>
      <nav aria-label="主导航">
        <a v-for="n in nav" :key="n.id" :href="`#/${n.id}`" :aria-current="page === n.id ? 'page' : undefined">
          {{ n.name }}<span v-if="n.id === 'review' && waiting" class="count num">{{ waiting > 999 ? '999+' : waiting }}</span>
        </a>
      </nav>
      <a href="#/tasks" class="phase muted small num">{{ progress }}</a>
    </header>
    <div v-if="store.state?.nas?.state === 'expired'" class="banner" role="alert">
      飞牛的登录已失效，识别和写入已暂停。<a href="#/settings">重新登录</a>
    </div>
    <div v-if="store.tasks?.writes_stopped" class="banner" role="alert">
      写入飞牛连续失败，已停止写入。<a href="#/tasks">查看原因</a>
    </div>
    <main>
      <Review v-if="page === 'review'" />
      <Duplicates v-else-if="page === 'duplicates'" />
      <Albums v-else-if="page === 'albums'" />
      <Tasks v-else-if="page === 'tasks'" />
      <Settings v-else />
    </main>
    <UndoBar />
  </template>
  <Gate v-else-if="store.state" />
</template>

<style scoped>
.top {
  position: sticky; top: 0; z-index: 20; height: var(--bar); padding: 0 20px;
  display: flex; align-items: center; gap: 28px; background: var(--panel); border-bottom: 1px solid var(--line);
}
.brand { font-size: 15px; white-space: nowrap; }
nav { display: flex; gap: 4px; height: 100%; }
nav a {
  display: flex; align-items: center; gap: 6px; padding: 0 12px; color: var(--muted); text-decoration: none;
  border-bottom: 2px solid transparent; border-top: 2px solid transparent; white-space: nowrap;
}
nav a:hover { color: var(--text); }
nav a[aria-current] { color: var(--text); font-weight: 600; border-bottom-color: var(--accent); }
.count { font-size: 12px; line-height: 18px; padding: 0 7px; border-radius: 9px; background: var(--accent-soft); color: var(--accent); }
.phase { margin-left: auto; text-decoration: none; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.banner { background: var(--warn-bg); color: var(--warn-text); padding: 9px 20px; text-align: center; }
.banner a { color: inherit; font-weight: 600; }
@media (max-width: 720px) {
  .top { padding: 0 14px; gap: 12px; }
  nav {
    position: fixed; z-index: 30; inset: auto 0 0; height: calc(var(--bar) + env(safe-area-inset-bottom)); padding-bottom: env(safe-area-inset-bottom);
    background: var(--panel); border-top: 1px solid var(--line);
  }
  nav a { flex: 1; justify-content: center; padding: 0; }
  nav a[aria-current] { border-bottom-color: transparent; border-top-color: var(--accent); }
  main { padding-bottom: calc(var(--bar) + env(safe-area-inset-bottom)); }
}
</style>
