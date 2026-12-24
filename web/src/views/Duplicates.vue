<script setup lang="ts">
import { NButton, NModal, NProgress, NSpin, useMessage, type MessageReactive } from 'naive-ui'
import { computed, nextTick, ref, watch } from 'vue'
import { api, type DupGroup, type DupSummary, type DupTier, type Settings } from '../api'
import Compare from '../parts/Compare.vue'
import DuplicateGroup from '../parts/DuplicateGroup.vue'
import { num, offerUndo, phaseText, range, store, usePoll, useRun } from '../store'

const PAGE = 20
const tabs: { id: DupTier; name: string; hint: string }[] = [
  { id: 'same', name: '几乎相同', hint: '只有尺寸、格式或压缩不同，已替你选好要删的' },
  { id: 'cropped', name: '裁剪过', hint: '一张是另一张的一部分，由你选择' },
  { id: 'different', name: '局部不同', hint: '水印、文字或差分图，由你选择' },
]
const tab = ref<DupTier>('same')
const hint = computed(() => tabs.find((t) => t.id === tab.value)!.hint)
const summary = ref<DupSummary | null>(null)
const scope = ref('')
const groups = ref<DupGroup[]>([])
const removed = ref(new Map<number, Set<number>>()) // 组内第一张的编号 → 要删的
const loading = ref(false)
const { run, busy } = useRun()
const { run: loadScope } = useRun()
const message = useMessage()

const running = computed(() => ['fingerprints', 'comparing'].includes(summary.value?.phase ?? ''))
const left = computed(() => (summary.value ? summary.value.total - summary.value.compared - summary.value.failed : 0))
// 读取占大部分时间，比对算剩下的一成
const percent = computed(() => {
  const s = summary.value
  return s?.total ? Math.floor(((s.printed + s.failed) * 90 + (s.compared + s.failed) * 10) / s.total) : 0
})
const refresh = usePoll(async () => {
  summary.value = await api<DupSummary>('GET', '/duplicates')
  if (groups.value.length < PAGE && !loading.value && summary.value.groups[tab.value] > groups.value.length) await more()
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
let failure: MessageReactive | undefined
/** 查重进行中列表会插入新的组，所以往前多读一些，重复的跳过 */
async function more(fresh = false) {
  const ticket = ++wanted
  loading.value = true
  const have = fresh ? 0 : groups.value.length
  try {
    const limit = fresh ? Math.min(Math.max(PAGE, groups.value.length), 100) : Math.min(have, 80) + PAGE
    const list = await api<DupGroup[]>('GET', `/duplicates/groups?tier=${tab.value}&offset=${Math.max(0, have - 80)}&limit=${limit}`)
    if (ticket !== wanted) return // 已经切换了分类，或有更新的请求
    failure?.destroy()
    const before = new Map(groups.value.map((g) => [key(g), { ids: ids(g), removed: removed.value.get(key(g))! }]))
    if (fresh) [groups.value, removed.value] = [[], new Map()]
    const seen = new Set(groups.value.flatMap((g) => g.photos.map((p) => p.id)))
    for (const g of list.filter((g) => !g.photos.some((p) => seen.has(p.id)))) {
      groups.value.push(g)
      const old = before.get(key(g))
      removed.value.set(key(g), old?.ids === ids(g) ? old.removed : suggest(g)) // 重新读取时保留用户已经点选的
    }
  } catch (e) {
    if (ticket !== wanted) return
    failure?.destroy()
    failure = message.error(e instanceof Error ? e.message : String(e), { duration: 6000, closable: true })
  } finally {
    if (ticket === wanted) loading.value = false
  }
}
watch(tab, () => { viewing.value = null; [groups.value, removed.value] = [[], new Map()]; void more(true) })

function toggle(g: DupGroup, id: number) {
  const set = removed.value.get(key(g))!
  if (set.delete(id)) return
  if (summary.value?.keep_one && set.size === g.photos.length - 1) {
    message.warning('每组至少留一张，可以在设置里关闭这个限制')
    return
  }
  set.add(id)
}

async function done(list: DupGroup[], batch: number, text: string, seconds: number) {
  const gone = new Set(list.map(key))
  groups.value = groups.value.filter((g) => !gone.has(key(g)))
  offerUndo(batch, text, seconds, async () => {
    void refresh()
    await more(true)
    if (viewing.value) show(key(list[0])) // 正在对比时回到刚才那组
  })
  await refresh()
}
const send = async (list: DupGroup[]) => {
  const body = list.map((g) => ({ photos: g.photos.map((p) => p.id), remove: [...removed.value.get(key(g))!] }))
  const r = await api<{ batch: number; removing: number; undo_seconds: number }>('POST', '/duplicates/resolve', { groups: body })
    .catch((e) => { void more(true); throw e }) // 多半是页面过时，重新读取
  await done(list, r.batch, `${r.removing} 张将移到飞牛回收站`, r.undo_seconds)
}
const keepAll = (g: DupGroup) => run(async () => {
  const r = await api<{ batch: number; undo_seconds: number }>('POST', '/duplicates/dismiss', { ids: g.photos.map((p) => p.id) })
  await done([g], r.batch, '这组都保留，不再提示', r.undo_seconds)
})

// ---- 需要再确认的：批量处理、整组全删 ----
const asking = ref(false)
const pending = ref<DupGroup[]>([]) // 关闭动画期间仍要显示，所以不随 asking 清空
const amount = computed(() => pending.value.reduce((n, g) => n + (removed.value.get(key(g))?.size ?? 0), 0))
const everything = computed(() => pending.value.length === 1 && amount.value === pending.value[0].photos.length)
const ask = (list: DupGroup[]) => { pending.value = list; asking.value = true }
const batch = computed(() => groups.value.filter((g) => {
  const n = removed.value.get(key(g))?.size ?? 0
  return g.tier === 'same' && n > 0 && n < g.photos.length && !careful(g)
}))
const remove = (g: DupGroup) => (removed.value.get(key(g))!.size === g.photos.length ? ask([g]) : void run(() => send([g])))
const confirm = () => run(async () => {
  if (!asking.value) return
  try { await send(pending.value) } finally { asking.value = false }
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
  if (at.value >= groups.value.length - 3 && !loading.value && (summary.value?.groups[tab.value] ?? 0) > groups.value.length) void more()
})
const list = ref<HTMLElement>()
async function close() {
  const id = viewing.value?.start
  viewing.value = null
  await nextTick()
  const button = list.value?.querySelector<HTMLElement>(`[data-photo="${id}"] .look`)
  button?.focus()
  button?.scrollIntoView({ block: 'nearest' })
}

const start = () => run(async () => { await api('POST', '/duplicates/start', {}); await refresh() })
</script>

<template>
  <div v-if="!summary" class="empty"><NSpin /></div>
  <div v-else-if="!summary.enabled && !summary.groups.same && !summary.groups.cropped && !summary.groups.different" class="wide">
    <section class="panel intro">
      <h1>查找重复和相似的照片</h1>
      <p>会比对 {{ num(summary.total) }} 张照片：{{ scope }}。范围跟随<a href="#/settings">设置</a>里的扫描范围。</p>
      <p>找到后由你选择保留哪些，其余的移到飞牛回收站，30 天内可以还原。没有你的确认，不会删除任何照片。</p>
      <p class="muted">第一次需要读取全部照片，比较久，可以关掉网页；之后只处理新增的照片。</p>
      <div><NButton type="primary" size="large" :loading="busy" @click="start">开始查重</NButton></div>
    </section>
  </div>
  <template v-else>
    <div class="tabs" role="tablist" aria-label="查重分类">
      <button v-for="t in tabs" :key="t.id" class="plain" role="tab" :aria-selected="tab === t.id" @click="tab = t.id">
        {{ t.name }} <span class="num muted">{{ num(summary.groups[t.id]) }}</span>
      </button>
      <span class="muted small hint">{{ hint }}</span>
      <NButton v-if="tab === 'same' && batch.length > 1" class="all" :disabled="busy" @click="ask(batch)">处理已显示的 {{ batch.length }} 组…</NButton>
    </div>
    <div class="body">
      <div v-if="left > 0 && summary.enabled" class="progress">
        <NProgress type="line" :percentage="percent" color="var(--accent)" :height="6" :show-indicator="false" :processing="running" />
        <p class="muted small num">{{ running ? '正在查重' : phaseText(store.tasks) }}，还剩 {{ num(left) }} 张。已找到的可以先处理。</p>
      </div>
      <p v-if="summary.error && store.state?.nas?.state === 'ok'" class="bad small">{{ summary.error }}（会自动重试）</p>
      <p v-if="summary.remove_error" class="bad small">上次有照片没有移到回收站：{{ summary.remove_error }}。照片仍在图库里，可以重新选择。</p>

      <div v-if="!groups.length" class="empty">
        <NSpin v-if="loading" />
        <template v-else>
          <h2>{{ summary.incomplete ? '还缺少照片信息' : { same: '没有几乎相同的照片', cropped: '没有裁剪过的照片', different: '没有局部不同的照片' }[tab] }}</h2>
          <p v-if="summary.incomplete" class="muted">正在从飞牛读取分辨率和大小，读完后会列出来。</p>
          <p v-else class="muted">{{ left > 0 ? '还在查找中。' : summary.enabled ? '新增的照片会自动查重。' : '自动查重已在设置里关闭。' }}</p>
        </template>
      </div>
      <div v-else ref="list" class="groups">
        <DuplicateGroup v-for="g in groups" :key="key(g)" :group="g" :removed="removed.get(key(g))!" :inherit="summary.inherit_albums" :busy="busy"
          @toggle="toggle(g, $event)" @zoom="show(key(g), $event)" @remove="remove(g)" @keep="keepAll(g)" />
        <NButton v-if="summary.groups[tab] > groups.length" class="more" :loading="loading" @click="more()">显示更多</NButton>
      </div>
    </div>
  </template>

  <Compare v-if="current && summary" :group="current" :start="viewing!.start" :removed="removed.get(key(current))!" :inherit="summary.inherit_albums" :busy="busy" :locked="asking"
    :position="`${at + 1} / ${num(Math.max(summary.groups[tab], groups.length))}`" :first="at === 0" :last="at === groups.length - 1"
    @close="close" @move="move" @toggle="toggle(current, $event)" @remove="remove(current)" @keep="keepAll(current)" />

  <NModal :show="asking" preset="dialog" type="error" :title="everything ? '整组照片都删除？' : `删除 ${amount} 张重复照片？`" positive-text="移到回收站" negative-text="取消"
    :positive-button-props="{ type: 'error' }" :loading="busy" :mask-closable="!busy" @positive-click="confirm(), false"
    @negative-click="asking = false" @close="asking = false" @mask-click="asking = false" @esc="asking = false">
    <p v-if="everything">这 {{ amount }} 张相似的照片一张都不保留，它们的相册归类也会消失。</p>
    <p v-else>共 {{ pending.length }} 组，保留 {{ pending.reduce((n, g) => n + g.photos.length, 0) - amount }} 张，其余 {{ amount }} 张移到飞牛相册的回收站。</p>
    <p class="gap"><b>30 天后飞牛会把原图从磁盘彻底删除</b>。在那之前，可以到飞牛相册的回收站里还原。</p>
  </NModal>
</template>

<style scoped>
.intro { padding: 24px; display: grid; gap: 12px; max-width: 720px; margin: 0 auto; }
.tabs { position: sticky; top: var(--bar); z-index: 10; display: flex; align-items: center; gap: 6px; padding: 12px 20px; background: var(--bg); }
.tabs > .plain { padding: 5px 13px; border-radius: 7px; white-space: nowrap; }
.tabs > .plain:hover { background: var(--hole); }
.tabs [aria-selected="true"] { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
.tabs [aria-selected="true"] span { color: inherit; font-weight: 400; }
.hint { margin-left: 10px; }
.all { margin-left: auto; }
.body { padding: 0 20px 90px; display: grid; gap: 14px; }
.progress { display: grid; gap: 4px; }
.groups { display: grid; align-items: start; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(min(100%, 450px), 1fr)); }
.more { grid-column: 1 / -1; justify-self: center; }
.intro a { color: var(--accent); }
.gap { margin-top: 8px; }
@media (max-width: 720px) {
  .tabs { padding: 10px 14px; gap: 2px; flex-wrap: wrap; }
  .tabs > .plain { padding: 5px 8px; }
  .hint { display: none; }
  .all { flex-basis: 100%; margin: 6px 0 0; }
  .body { padding: 0 14px 24px; }
}
</style>
