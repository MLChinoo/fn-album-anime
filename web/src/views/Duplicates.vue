<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import { api, type DupGroup, type DupSummary, type DupTier, type Rest, type Settings } from '../api'
import ActionBar from '../parts/ActionBar.vue'
import Blank from '../parts/Blank.vue'
import Closing from '../parts/Closing.vue'
import Compare from '../parts/Compare.vue'
import Confirm from '../parts/Confirm.vue'
import DuplicateGroup from '../parts/DuplicateGroup.vue'
import Tabs from '../parts/Tabs.vue'
import { complain, notify, num, offerUndo, phaseText, range, store, usePoll, useRun } from '../store'

const PAGE = 20
const MOST = 100
const tabs: { id: DupTier; name: string; hint: string }[] = [
  { id: 'same', name: '几乎相同', hint: '只有尺寸、格式或压缩不同，已替你选好要删的' },
  { id: 'cropped', name: '裁剪过', hint: '一张是另一张的一部分，由你选择' },
  { id: 'different', name: '局部不同', hint: '水印、文字或差分图，由你选择' },
]
const tab = ref<DupTier>('same')
const summary = ref<DupSummary | null>(null)
const scope = ref('')
const groups = ref<DupGroup[]>([])
/** 还有多少组没显示 */
const rest = ref(0)
const removed = ref(new Map<number, Set<number>>()) // 组内第一张的编号 → 要删的
const loading = ref(false)
const { run, busy } = useRun()
const { run: loadScope } = useRun()

const running = computed(() => ['fingerprints', 'comparing'].includes(summary.value?.phase ?? ''))
const left = computed(() => (summary.value ? summary.value.total - summary.value.compared - summary.value.failed : 0))
// 读取占大部分时间，比对算剩下的一成
const percent = computed(() => {
  const s = summary.value
  return s?.total ? Math.floor(((s.printed + s.failed) * 90 + (s.compared + s.failed) * 10) / s.total) : 0
})
const refresh = usePoll(async () => {
  summary.value = await api<DupSummary>('GET', '/duplicates')
  if (loading.value || summary.value.changes === seen) return
  // 不足一页，或者已经全部显示：新找到的直接接在后面。太多时等用户点“显示更多”
  const room = groups.value.length < PAGE || (!rest.value && groups.value.length < MOST)
  await read({ limit: room ? PAGE : 0, quiet: seen !== undefined || !!groups.value.length })
}, 5)
void loadScope(async () => {
  const s = await api<Settings>('GET', '/settings')
  scope.value = `${range(s.since, s.until) || '全部日期'}的照片，包括已归类的${s.skip_camera ? '，不含 HEIC 和相机 RAW' : ''}`
})

const key = (g: DupGroup) => g.photos[0].id
const ids = (g: DupGroup) => g.photos.map((p) => p.id).join()
/** 相机原片和动态照片不能用普通图片代替；不知道分辨率的比不出好坏。都必须由用户逐组决定 */
const careful = (g: DupGroup) => g.photos.some((p) => p.camera || p.live || !(p.width * p.height * p.size))
/** 几乎相同的默认只留第一张；其余由用户决定 */
const suggest = (g: DupGroup) => new Set(g.tier === 'same' && !careful(g) ? g.photos.slice(1).map((p) => p.id) : [])

let wanted = 0
/** 核对到了数据库的哪次改动 */
let seen: number | undefined
/** 别处处理完的刚去掉，后面的组移了位置：稍等再接受删除，免得点到别的组 */
let settled = 0
let retract = () => {}
/** 和后端核对：不需要处理了的去掉，还没显示的接在后面。again 是按顺序重新读一遍，quiet 是后台核对，不显示进度和错误 */
async function read({ limit = PAGE, again = false, quiet = false } = {}) {
  const ticket = ++wanted
  if (!quiet) loading.value = true
  seen = summary.value?.changes
  try {
    const have = again ? [] : groups.value.map((g) => g.photos.map((p) => p.id))
    const r = await api<Rest & { groups: DupGroup[] }>('POST', '/duplicates/groups', { tier: tab.value, have, limit })
    if (ticket !== wanted) return // 已经切换了分类，或有更新的请求
    retract()
    const old = new Map(groups.value.map((g) => [ids(g), removed.value.get(key(g))!]))
    const gone = new Set(again ? groups.value.map(key) : r.gone)
    if (!again) {
      if (viewing.value && gone.delete(viewing.value.key)) seen = undefined // 正在对比的先留着
      if (gone.size) settled = performance.now() + 700
    }
    for (const g of r.groups) removed.value.set(key(g), old.get(ids(g)) ?? suggest(g)) // 重新读取时保留用户已经点选的
    if (gone.size || r.groups.length) groups.value = [...groups.value.filter((g) => !gone.has(key(g))), ...r.groups]
    rest.value = r.left
  } catch (e) {
    if (ticket !== wanted) return
    seen = undefined
    if (quiet) return // 断线由顶部横幅提示
    retract()
    retract = complain(e)
  } finally {
    if (ticket === wanted) loading.value = false
  }
}
/** 从头重新读，已经显示了多少就读多少 */
const reread = () => read({ limit: Math.min(Math.max(PAGE, groups.value.length), MOST), again: true })
watch(tab, () => { viewing.value = null; [groups.value, removed.value, rest.value] = [[], new Map(), 0]; void read() })

function toggle(g: DupGroup, id: number) {
  const set = removed.value.get(key(g))!
  if (set.delete(id)) return
  if (summary.value?.keep_one && set.size === g.photos.length - 1) {
    notify('每组至少留一张，可以在设置里关闭这个限制', 'warn')
    return
  }
  set.add(id)
}

async function done(list: DupGroup[], batch: number, text: string, seconds: number) {
  const gone = new Set(list.map(key))
  groups.value = groups.value.filter((g) => !gone.has(key(g)))
  offerUndo(batch, text, seconds, async () => {
    void refresh()
    await reread()
    if (viewing.value) show(key(list[0])) // 正在对比时回到刚才那组
  })
  await refresh()
}
const send = async (list: DupGroup[]) => {
  const body = list.map((g) => ({ photos: g.photos.map((p) => p.id), remove: [...removed.value.get(key(g))!] }))
  const r = await api<{ batch: number; removing: number; undo_seconds: number }>('POST', '/duplicates/resolve', { groups: body })
    .catch((e) => { void reread(); throw e }) // 多半是页面过时，重新读取
  await done(list, r.batch, `${r.removing} 张将移到飞牛回收站`, r.undo_seconds)
}
const keepAll = (g: DupGroup) => run(async () => {
  if (performance.now() < settled) return
  const r = await api<{ batch: number; undo_seconds: number }>('POST', '/duplicates/dismiss', { ids: g.photos.map((p) => p.id) })
  await done([g], r.batch, '这组都保留，不再提示', r.undo_seconds)
})

// ---- 需要再确认的：批量处理、整组全删 ----
const asking = shallowRef<DupGroup[]>()
const amount = computed(() => asking.value?.reduce((n, g) => n + (removed.value.get(key(g))?.size ?? 0), 0) ?? 0)
const everything = computed(() => asking.value?.length === 1 && amount.value === asking.value[0].photos.length)
const batch = computed(() => groups.value.filter((g) => {
  const n = removed.value.get(key(g))?.size ?? 0
  return g.tier === 'same' && n > 0 && n < g.photos.length && !careful(g)
}))
function remove(g: DupGroup) {
  if (performance.now() < settled) return
  if (removed.value.get(key(g))!.size === g.photos.length) asking.value = [g]
  else void run(() => send([g]))
}
const confirm = () => run(async () => {
  if (!asking.value) return
  try { await send(asking.value) } finally { asking.value = undefined }
})

// ---- 并排对比 ----
/** 正在对比的组；处理完后这个位置就是下一组 */
const viewing = ref<{ key: number; at: number; start: number } | null>(null)
const current = computed(() => {
  const v = viewing.value
  return v ? groups.value.find((g) => key(g) === v.key) ?? groups.value[Math.min(v.at, groups.value.length - 1)] ?? null : null
})
const at = computed(() => (current.value ? groups.value.indexOf(current.value) : -1))
function show(k: number, start = k) {
  const i = groups.value.findIndex((g) => key(g) === k)
  if (i >= 0) viewing.value = { key: k, at: i, start }
}
const move = (step: number) => { const g = groups.value[at.value + step]; if (g) show(key(g)) }
watch([current, at], () => {
  const v = viewing.value
  if (!v) return
  if (!current.value) return void (viewing.value = null) // 这一类全部处理完了
  if (key(current.value) !== v.key) show(key(current.value))
  if (at.value >= groups.value.length - 3 && !loading.value && rest.value) void read()
})
const list = ref<HTMLElement>()
let opened = 0
watch(viewing, (v) => { if (v) opened = v.start })
/** 收起对比后，焦点回到当初点开的那张 */
function back() {
  const button = list.value?.querySelector<HTMLElement>(`[data-photo="${opened}"] .look`)
  button?.focus()
  button?.scrollIntoView({ block: 'nearest' })
}

const start = () => run(async () => { await api('POST', '/duplicates/start', {}); await refresh() })
</script>

<template>
  <Blank v-if="!summary" wait title="正在读取" en="Loading" />
  <section v-else-if="!summary.enabled && !summary.groups.same && !summary.groups.cropped && !summary.groups.different" class="wide">
    <div class="ef-head"><h1>查找重复和相似的照片</h1></div>
    <div class="intro">
      <p>会比对 {{ num(summary.total) }} 张照片：{{ scope }}。范围跟随<a href="#/settings" class="link">设置</a>里的扫描范围。</p>
      <p>找到后由你选择保留哪些，其余的移到飞牛回收站，30 天内可以还原。没有你的确认，不会删除任何照片。</p>
      <p class="muted">第一次需要读取全部照片，比较久，可以关掉网页；之后只处理新增的照片。</p>
    </div>
    <ActionBar><button type="button" class="ef-btn go" :aria-busy="busy || undefined" @click="start">开始查重</button></ActionBar>
  </section>
  <template v-else>
    <Tabs v-model="tab" label="查重分类" :tabs="tabs" :count="(t) => summary!.groups[t]" />
    <div class="body">
      <div v-if="left > 0 && summary.enabled" class="ef-progress">
        <span>{{ running ? '正在查重' : phaseText(store.tasks) }}，还剩 {{ num(left) }} 张。已找到的可以先处理。</span><span class="ef-field">{{ percent }}%</span><i :style="{ '--p': percent / 100 }" />
      </div>
      <p v-if="summary.error && store.state?.nas?.state === 'ok'" class="ef-notice" data-flag="出错"><span>{{ summary.error }}（会自动重试）</span></p>
      <p v-if="summary.remove_error" class="ef-notice" data-flag="出错"><span>上次有照片没有移到回收站：{{ summary.remove_error }}。照片仍在图库里，可以重新选择。</span></p>

      <Blank v-if="!groups.length && (loading || rest)" wait title="正在读取" en="Loading" />
      <Blank v-else-if="!groups.length" :title="summary.incomplete ? '还缺少照片信息' : { same: '没有几乎相同的照片', cropped: '没有裁剪过的照片', different: '没有局部不同的照片' }[tab]" en="Duplicates">
        <p v-if="summary.incomplete">正在从飞牛读取分辨率和大小，读完后会列出来。</p>
        <p v-else>{{ left > 0 ? '还在查找中。' : summary.enabled ? '新增的照片会自动查重。' : '自动查重已在设置里关闭。' }}</p>
        <p v-if="tab !== 'same'">相似度低于 {{ Math.round(summary.min_similarity * 100) }}% 的没有列出，可以在<a href="#/settings" class="link">设置</a>里调整。</p>
      </Blank>
      <div v-else ref="list" class="groups">
        <DuplicateGroup v-for="g in groups" :key="key(g)" :group="g" :removed="removed.get(key(g))!" :inherit="summary.inherit_albums" :busy="busy"
          @toggle="toggle(g, $event)" @zoom="show(key(g), $event)" @remove="remove(g)" @keep="keepAll(g)" />
        <button v-if="rest" type="button" class="ef-btn more" :aria-busy="loading || undefined" @click="read()">显示更多</button>
      </div>
    </div>
    <ActionBar v-if="tab === 'same' && batch.length > 1" label="每组留下建议保留的那张，删除前会再问一次。">
      <button type="button" class="ef-btn go" :disabled="busy" @click="asking = batch">处理已显示的 {{ batch.length }} 组…</button>
    </ActionBar>
  </template>

  <Closing><Compare v-if="current && summary" :group="current" :start="viewing!.start" :removed="removed.get(key(current))!" :inherit="summary.inherit_albums" :busy="busy" :locked="!!asking" :after="back"
    :position="`${at + 1} / ${num(groups.length + rest)}`" :first="at === 0" :last="at === groups.length - 1"
    @close="viewing = null" @move="move" @toggle="toggle(current, $event)" @remove="remove(current)" @keep="keepAll(current)" /></Closing>

  <Closing><Confirm v-if="asking" :title="everything ? '整组照片都删除？' : `删除 ${amount} 张重复照片？`" action="移到回收站" removing :busy="busy" @close="asking = undefined" @confirm="confirm">
    <p v-if="everything">这 {{ amount }} 张相似的照片一张都不保留，它们的相册归类也会消失。</p>
    <p v-else>共 {{ asking.length }} 组，保留 {{ asking.reduce((n, g) => n + g.photos.length, 0) - amount }} 张，其余 {{ amount }} 张移到飞牛相册的回收站。</p>
    <p><b>30 天后飞牛会把原图从磁盘彻底删除</b>。在那之前，可以到飞牛相册的回收站里还原。</p>
  </Confirm></Closing>
</template>

<style scoped>
.intro { display: grid; gap: 0.9rem; max-width: 44rem; font-size: 1.05rem; }
.body { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1rem; padding: 1rem var(--ef-pad) 2.5rem; }
.ef-notice span { min-width: 0; overflow-wrap: anywhere; }
/* 照片多的组占得宽一些，免得把旁边的组也撑高；空出来的位置由后面的组补上 */
.groups { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 25rem), 1fr)); grid-auto-flow: dense; gap: 1.1rem; }
@media (min-width: 960px) {
  .groups > :deep(:has(li:nth-child(3))) { grid-column: span 2; }
  .groups > :deep(:has(li:nth-child(5))) { grid-column: 1 / -1; }
}
.more { grid-column: 1 / -1; justify-self: center; }
@media (max-width: 719px) { .body { padding-block: 0.8rem 1.5rem; } }
</style>
