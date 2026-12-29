<script setup lang="ts">
import { computed, ref } from 'vue'
import { api, type Event, type Place, type Write } from '../api'
import ActionBar from '../parts/ActionBar.vue'
import Closing from '../parts/Closing.vue'
import Confirm from '../parts/Confirm.vue'
import ScanTimes from '../parts/ScanTimes.vue'
import Thumb from '../parts/Thumb.vue'
import { eta, num, phaseText, range, refreshSummary, refreshTasks, scope, store, time, usePoll, useRun } from '../store'

const t = computed(() => store.tasks)
const { run, busy } = useRun()
const writes = ref<Write[]>([])
const events = ref<Event[]>([])
const limit = ref(100)
const poll = usePoll(async () => {
  const [w, e] = await Promise.all([api<Write[]>('GET', `/writes?limit=${limit.value}`), api<Event[]>('GET', `/events?limit=${limit.value}`), refreshTasks(), refreshSummary()])
  writes.value = w
  events.value = e
}, 4)
/** 后台任务要稍等片刻才会响应，所以过一秒再刷新一次 */
const act = (path: string, body: unknown, done?: string) => run(async () => { await api('POST', path, body); await poll(); setTimeout(poll, 1000) }, done)

const left = computed(() => (t.value?.phase === 'recognising' ? eta(t.value.photos.pending, t.value.seconds_per_photo) : ''))
const percent = computed(() => {
  const { recognised = 0, pending = 0 } = t.value?.photos ?? {}
  return recognised + pending ? Math.floor((recognised / (recognised + pending)) * 100) : t.value?.last_scan ? 100 : 0
})
const places: [Place, string][] = [['sorted', '已归类'], ['writing', '等待写入'], ['ignored', '已忽略'], ['review', '待审核'], ['new', '待识别']]
/** 加起来就是总数。平时没有等待写入的，不列出 */
const shown = computed(() => places.filter(([id]) => id !== 'writing' || t.value?.photos.writing))
const states = { queued: '等待写入', writing: '正在写入', done: '已加入', failed: '失败' }
const showing = ref<'writes' | 'events'>('writes')
const resuming = ref(false)
const resume = async () => { await act('/writes/resume', {}, '已恢复写入'); resuming.value = false }
</script>

<template>
  <section class="wide">
    <template v-if="t">
      <div class="ef-head">
        <h1>{{ phaseText(t) }}<small>Tasks</small></h1>
        <ScanTimes next />
      </div>
      <div class="ef-figs">
        <div v-for="[id, name] in shown" :key="id" :class="{ 'is-alert': id === 'review' && t.photos.review }"><b>{{ num(t.photos[id]) }}</b><span>张{{ name }}</span></div>
      </div>
      <div class="ef-progress">
        <span class="muted"><template v-if="t.since || t.until">范围：{{ range(t.since, t.until) }}，</template>{{ scope(t.photos) }}<template v-if="left">还需{{ left }}。</template><template v-if="t.references_pending">参考库还差 {{ num(t.references_pending) }} 张。</template></span>
        <span class="ef-field">识别进度 {{ percent }}%</span><i :style="{ '--p': percent / 100 }" />
      </div>
      <p v-if="t.error && store.state?.nas?.state === 'ok'" class="ef-notice" data-flag="出错"><span>{{ t.error }}（会自动重试）</span></p>
      <p v-if="t.failed" class="ef-notice"><span>有 {{ num(t.failed) }} 张照片识别失败，已放到“未识别”。</span><button type="button" class="ef-btn small" :disabled="busy" @click="act('/tasks/retry', {}, '已重新加入识别')">重试</button></p>

      <div class="blocks">
        <section v-if="t.duplicates" class="ef-panel">
          <h2>查重<a href="#/duplicates" class="link">查看结果</a></h2>
          <ul class="ef-ledger">
            <li><span>扫描范围内的照片</span><b class="num">{{ num(t.duplicates.total) }}</b></li>
            <li><span>已比对</span><b class="num">{{ num(t.duplicates.compared) }}</b></li>
            <li v-if="t.duplicates.failed"><span>读取失败，已跳过</span><b class="num">{{ num(t.duplicates.failed) }}</b></li>
            <li v-if="t.removing"><span>等待移到回收站</span><b class="num warn">{{ num(t.removing) }}</b></li>
          </ul>
        </section>
        <section v-if="t.writes_queued || t.writes_failed || t.writes_stopped" class="ef-panel">
          <h2>写入飞牛</h2>
          <ul class="ef-ledger">
            <li><span>等待写入</span><b class="num">{{ num(t.writes_queued) }}</b></li>
            <li v-if="t.writes_failed"><span>写入失败</span><b class="num warn">{{ num(t.writes_failed) }}</b></li>
          </ul>
          <p v-if="t.writes_stopped" class="ef-notice" data-flag="停止"><span>连续失败，已停止写入：{{ t.writes_stopped }}</span></p>
          <button v-if="t.writes_stopped || t.writes_failed" type="button" class="ef-btn" @click="resuming = true">重试写入…</button>
        </section>
      </div>
    </template>

    <div class="choices" role="radiogroup" aria-label="记录">
      <label><input v-model="showing" type="radio" name="showing" value="writes" />写入记录</label>
      <label><input v-model="showing" type="radio" name="showing" value="events" />运行日志</label>
    </div>
    <template v-if="showing === 'writes'">
      <p v-if="!writes.length" class="muted none">还没有写入过照片。</p>
      <ul v-else class="log">
        <li v-for="w in writes" :key="w.id">
          <span class="cover"><Thumb :id="w.photo_id" alt="" /></span>
          <span class="what"><b>{{ w.album ?? '已删除的相册' }}</b><small v-if="w.error">{{ w.error }}</small></span>
          <span class="ef-state" :class="{ 'is-alert': w.state === 'failed', 'is-draft': w.state === 'queued' }">{{ states[w.state] }}</span>
          <time class="ef-field">{{ time(w.at) }}</time>
        </li>
      </ul>
    </template>
    <template v-else>
      <p v-if="!events.length" class="muted none">还没有日志。</p>
      <ul v-else class="log events">
        <li v-for="(e, i) in events" :key="i"><time class="ef-field">{{ time(e.at) }}</time><span class="what"><span v-if="e.level === 'error'" class="ef-state is-alert">出错</span>{{ e.message }}</span></li>
      </ul>
    </template>
    <button v-if="limit < 500 && Math.max(writes.length, events.length) >= limit" type="button" class="ef-btn more" @click="limit = 500; poll()">显示更多</button>

    <ActionBar v-if="t">
      <button type="button" class="ef-btn" :disabled="busy" @click="act('/tasks/pause', { paused: !t.paused })">{{ t.paused ? '继续识别' : '暂停识别' }}</button>
      <button type="button" class="ef-btn go" :disabled="['scanning', 'disconnected'].includes(t.phase)" :aria-busy="busy || undefined" @click="act('/tasks/scan', {}, t.paused ? '马上开始扫描图库，识别仍然暂停' : '马上开始扫描图库')">立即扫描</button>
    </ActionBar>
    <Closing><Confirm v-if="resuming" title="重试写入？" action="继续写入" :busy="busy" @close="resuming = false" @confirm="resume">
      <p>会把等待和失败的照片加入对应的飞牛相册。</p>
    </Confirm></Closing>
  </section>
</template>

<style scoped>
.ef-head > .ef-facts { grid-column: 1 / -1; }
.ef-figs { display: flex; flex-wrap: wrap; max-width: 50rem; }
.ef-figs > div { flex: 1 0 8rem; }
.ef-progress { margin-top: 1.4rem; }
.ef-notice { margin-top: 1rem; align-items: center; }
.ef-notice span { min-width: 0; overflow-wrap: anywhere; }
.blocks { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(22rem, 100%), 1fr)); gap: 1.1rem; margin-top: 1.75rem; }
.ef-panel > .ef-btn { margin-top: 1rem; }
.ef-ledger > li:last-child { border-bottom: 0; }
.choices { margin: 2rem 0 0.8rem; }
.log { border-top: 1px solid var(--ef-ink); }
.log li { display: flex; align-items: center; gap: 1rem; padding: 0.5rem 0; border-bottom: 1px solid var(--ef-rule); }
.cover { flex: none; width: 2.6rem; height: 3.2rem; overflow: hidden; background: var(--ef-chip); font-size: 0; }
.cover :deep(.failed) { font-size: 0; }
.what { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.what small { display: block; color: var(--ef-ink-2); }
.what .ef-state { margin-right: 0.6em; }
time { white-space: nowrap; }
.events li { align-items: baseline; }
.none { padding: 1rem 0; }
.more { margin: 1.2rem auto 0; display: flex; }
@media (max-width: 719px) {
  /* 360 宽的手机上，“扫描和识别已完成”也能放在一行 */
  .ef-head { grid-template-columns: auto minmax(0.9rem, 1fr); column-gap: 0.5rem; }
  .ef-figs { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .ef-figs b { font-size: 1.7rem; }
  .log li { gap: 0.7rem; }
  .events li { display: block; }
  .events time { margin-right: 0.8em; }
}
</style>
