<script setup lang="ts">
import { NButton, NModal, NProgress, NSpin, useMessage, type MessageReactive } from 'naive-ui'
import { computed, nextTick, ref, watch } from 'vue'
import { api, type DupGroup, type DupPhoto, type DupSummary, type DupTier, type Settings } from '../api'
import DuplicateGroup from '../parts/DuplicateGroup.vue'
import Lightbox from '../parts/Lightbox.vue'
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
/** 相机原片和动态照片不能用普通图片代替，必须由用户逐组决定 */
const careful = (g: DupGroup) => g.photos.some((p) => p.camera || p.live)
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
    const list = await api<DupGroup[]>('GET', `/duplicates/groups?tier=${tab.value}&offset=${Math.max(0, have - 80)}&limit=${Math.min(have, 80) + PAGE}`)
    if (ticket !== wanted) return // 已经切换了分类，或有更新的请求
    failure?.destroy()
    if (fresh) [groups.value, removed.value] = [[], new Map()]
    const seen = new Set(groups.value.flatMap((g) => g.photos.map((p) => p.id)))
    for (const g of list.filter((g) => !g.photos.some((p) => seen.has(p.id)))) {
      groups.value.push(g)
      removed.value.set(key(g), suggest(g))
    }
  } catch (e) {
    if (ticket !== wanted) return
    failure?.destroy()
    failure = message.error(e instanceof Error ? e.message : String(e), { duration: 6000, closable: true })
  } finally {
    if (ticket === wanted) loading.value = false
  }
}
watch(tab, () => { [groups.value, removed.value] = [[], new Map()]; void more(true) })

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
  const ids = new Set(list.map(key))
  groups.value = groups.value.filter((g) => !ids.has(key(g)))
  offerUndo(batch, text, seconds, () => { void more(true); void refresh() })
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

// ---- 放大对比 ----
const zoom = ref<{ group: DupGroup; photo: DupPhoto } | null>(null)
const at = computed(() => (zoom.value ? zoom.value.group.photos.indexOf(zoom.value.photo) : -1))
const open = (g: DupGroup, id: number) => { zoom.value = { group: g, photo: g.photos.find((p) => p.id === id)! } }
const list = ref<HTMLElement>()
async function close() {
  const id = zoom.value?.photo.id
  zoom.value = null
  await nextTick()
  list.value?.querySelector<HTMLElement>(`[data-photo="${id}"] .look`)?.focus()
}
const out = (g: DupGroup, id: number) => removed.value.get(key(g))?.has(id) ?? false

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
          <h2>{{ { same: '没有几乎相同的照片', cropped: '没有裁剪过的照片', different: '没有局部不同的照片' }[tab] }}</h2>
          <p class="muted">{{ left > 0 ? '还在查找中。' : summary.enabled ? '新增的照片会自动查重。' : '自动查重已在设置里关闭。' }}</p>
        </template>
      </div>
      <div v-else ref="list" class="groups">
        <DuplicateGroup v-for="g in groups" :key="key(g)" :group="g" :removed="removed.get(key(g))!" :inherit="summary.inherit_albums" :busy="busy"
          @toggle="toggle(g, $event)" @zoom="open(g, $event)" @remove="remove(g)" @keep="keepAll(g)" />
        <NButton v-if="summary.groups[tab] > groups.length" class="more" :loading="loading" @click="more()">显示更多</NButton>
      </div>
    </div>
  </template>

  <Lightbox v-if="zoom" :id="zoom.photo.id" :name="zoom.photo.name" :taken="zoom.photo.taken" :first="at === 0" :last="at === zoom.group.photos.length - 1"
    @close="close" @move="zoom = { group: zoom.group, photo: zoom.group.photos[at + $event] }" @toggle="toggle(zoom.group, zoom.photo.id)">
    <span class="small num">{{ at + 1 }} / {{ zoom.group.photos.length }}</span>
    <NButton size="small" :type="out(zoom.group, zoom.photo.id) ? 'primary' : 'error'" @click="toggle(zoom.group, zoom.photo.id)">
      {{ out(zoom.group, zoom.photo.id) ? '改为保留' : '移到回收站' }}
    </NButton>
  </Lightbox>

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
