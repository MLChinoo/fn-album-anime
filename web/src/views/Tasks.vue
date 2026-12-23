<script setup lang="ts">
import { NButton, NPopconfirm, NProgress, NTabPane, NTabs } from 'naive-ui'
import { computed, ref } from 'vue'
import { api, type Event, type Write } from '../api'
import Thumb from '../parts/Thumb.vue'
import { num, phaseText, refreshTasks, store, time, usePoll, useRun } from '../store'

const t = computed(() => store.tasks)
const { run, busy } = useRun()
const writes = ref<Write[]>([])
const events = ref<Event[]>([])
const limit = ref(100)
const poll = usePoll(async () => {
  const [, w, e] = await Promise.all([refreshTasks(), api<Write[]>('GET', `/writes?limit=${limit.value}`), api<Event[]>('GET', `/events?limit=${limit.value}`)])
  writes.value = w
  events.value = e
  measure()
}, 4)
const act = (path: string, body: unknown, done?: string) => run(async () => { await api('POST', path, body); await poll() }, done)

// 用打开页面以来的实际速度估算剩余时间
let start: { at: number; pending: number } | null = null
const eta = ref('')
function measure() {
  if (t.value?.phase !== 'scanning') { start = null; eta.value = ''; return }
  start ??= { at: Date.now(), pending: t.value.pending }
  const done = start.pending - t.value.pending
  const seconds = (Date.now() - start.at) / 1000
  if (done < 0) { start = null; return }
  if (done < 10 || seconds < 30) return
  const left = (t.value.pending * seconds) / done
  eta.value = left < 3600 ? `约还需 ${Math.max(1, Math.round(left / 60))} 分钟` : `约还需 ${(left / 3600).toFixed(1)} 小时`
}
const done = computed(() => (t.value ? t.value.unsorted - t.value.pending : 0))
const percent = computed(() => (t.value?.unsorted ? Math.floor((done.value / t.value.unsorted) * 100) : 0))
const states = { queued: '等待写入', writing: '正在写入', done: '已加入', failed: '失败' }
</script>

<template>
  <div class="wide stack">
    <section v-if="t" class="panel box">
      <div class="row">
        <h1 class="grow">{{ phaseText(t) }}</h1>
        <NButton :loading="busy" @click="act('/tasks/pause', { paused: !t.paused })">{{ t.paused ? '继续识别' : '暂停识别' }}</NButton>
        <NButton type="primary" :disabled="t.paused || t.phase === 'syncing'" @click="act('/tasks/scan', {}, '马上开始同步图库')">立即扫描</NButton>
      </div>
      <NProgress type="line" :percentage="percent" color="var(--accent)" :height="8" :processing="t.phase === 'scanning'" />
      <p class="muted num">
        未归类照片 {{ num(t.unsorted) }} 张，已识别 {{ num(done) }} 张<template v-if="eta">，{{ eta }}</template>。<template v-if="t.references_pending">参考库还差 {{ num(t.references_pending) }} 张。</template>
        <template v-if="t.last_sync">上次同步：{{ time(t.last_sync) }}。</template>
      </p>
      <p v-if="t.error && store.state?.nas?.state === 'ok'" class="bad">{{ t.error }}（会自动重试）</p>
      <div v-if="t.failed" class="row"><span>有 {{ num(t.failed) }} 张照片识别失败，已跳过。</span><NButton size="small" @click="act('/tasks/retry', {}, '已重新加入识别')">重试</NButton></div>
    </section>

    <section v-if="t && (t.writes_queued || t.writes_failed || t.writes_stopped)" class="panel box">
      <h2>写入飞牛</h2>
      <p class="num">{{ num(t.writes_queued) }} 张等待写入<template v-if="t.writes_failed">，{{ num(t.writes_failed) }} 张失败</template>。</p>
      <p v-if="t.writes_stopped" class="bad">连续失败，已停止写入：{{ t.writes_stopped }}</p>
      <div v-if="t.writes_stopped || t.writes_failed">
        <NPopconfirm @positive-click="act('/writes/resume', {}, '已恢复写入')">
          <template #trigger><NButton size="small" type="primary">重试写入</NButton></template>
          会把等待和失败的照片加入对应的飞牛相册，继续吗？
        </NPopconfirm>
      </div>
    </section>

    <section class="panel box">
      <NTabs type="line" animated>
        <NTabPane name="writes" tab="写入记录">
          <p v-if="!writes.length" class="empty muted">还没有写入过照片</p>
          <ul v-else>
            <li v-for="w in writes" :key="w.id">
              <span class="cover"><Thumb :id="w.photo_id" alt="" /></span>
              <span class="grow">{{ w.album ?? '已删除的相册' }}<span v-if="w.error" class="bad small block">{{ w.error }}</span></span>
              <span :class="w.state === 'failed' ? 'bad' : 'muted'">{{ states[w.state] }}</span>
              <time class="muted small num">{{ time(w.at) }}</time>
            </li>
          </ul>
        </NTabPane>
        <NTabPane name="events" tab="运行日志">
          <p v-if="!events.length" class="empty muted">还没有日志</p>
          <ul v-else>
            <li v-for="(e, i) in events" :key="i"><time class="muted small num">{{ time(e.at) }}</time><span class="grow message" :class="{ bad: e.level === 'error' }">{{ e.message }}</span></li>
          </ul>
        </NTabPane>
      </NTabs>
      <NButton v-if="limit < 500 && Math.max(writes.length, events.length) >= limit" class="more" @click="limit = 500; poll()">显示更多</NButton>
    </section>
  </div>
</template>

<style scoped>
.box { padding: 18px 20px; display: grid; gap: 12px; }
ul { list-style: none; margin: 0; padding: 0; }
li { display: flex; align-items: center; gap: 14px; padding: 8px 0; border-bottom: 1px solid var(--line); }
li:last-child { border-bottom: 0; }
.cover { width: 36px; height: 44px; flex: none; border-radius: 5px; overflow: hidden; background: var(--hole); font-size: 0; }
.block { display: block; }
.message { overflow-wrap: anywhere; }
time { white-space: nowrap; }
.more { justify-self: center; }
</style>
