import { useMessage, type MessageReactive } from 'naive-ui'
import { onUnmounted, reactive, ref } from 'vue'
import { api, ApiError, whenUnauthorized, type DupPhoto, type State, type Summary, type Tasks } from './api'

export const store = reactive({
  state: null as State | null,
  offline: false,
  summary: null as Summary | null,
  tasks: null as Tasks | null,
})

export async function refreshState() {
  try {
    const s = await api<State>('GET', '/state')
    // 更新或退回版本后，载入新版网页
    if (store.state && store.state.version !== s.version) location.reload()
    store.state = s
    store.offline = false
  } catch (e) {
    store.offline = e instanceof ApiError && (e.status === 0 || e.status >= 500)
  }
}
whenUnauthorized(() => void refreshState())

export async function refreshSummary() { store.summary = await api<Summary>('GET', '/review') }
export async function refreshTasks() { store.tasks = await api<Tasks>('GET', '/tasks') }

/** 立即执行一次，之后每隔一段时间重复；页面不可见时暂停，离开时停止。 */
export function usePoll(f: () => Promise<unknown>, seconds: number) {
  let timer = 0
  let stopped = false
  const run = async () => {
    clearTimeout(timer)
    if (!document.hidden) await f().catch(() => {}) // 断线由顶部横幅提示
    if (!stopped) timer = window.setTimeout(run, seconds * 1000)
  }
  const visible = () => { if (!document.hidden) void run() }
  document.addEventListener('visibilitychange', visible)
  onUnmounted(() => { stopped = true; clearTimeout(timer); document.removeEventListener('visibilitychange', visible) })
  void run()
  return run
}

/** 执行用户操作：防止重复点击，出错时提示。失败返回 undefined。 */
export function useRun() {
  const message = useMessage()
  const busy = ref(false)
  let failure: MessageReactive | undefined
  async function run<T>(f: () => Promise<T>, success?: string): Promise<T | undefined> {
    if (busy.value) return
    busy.value = true
    failure?.destroy() // 重试时收起上一次的错误
    failure = undefined
    try {
      const r = await f()
      if (success) message.success(success)
      return r
    } catch (e) {
      failure = message.error(e instanceof Error ? e.message : String(e), { duration: 6000, closable: true })
    } finally {
      busy.value = false
    }
  }
  return { run, busy }
}

// ---- 撤销 ----

/** 撤销：审核操作按批次号撤销，其他操作自带撤销方法 */
export interface Undo { undo: number | (() => Promise<unknown>); text: string; until: number; restore: () => void }
/** 仍可撤销的操作，最近的在最后 */
export const undos = ref<Undo[]>([])

export function offerUndo(undo: Undo['undo'], text: string, seconds: number, restore: () => void) {
  undos.value.push({ undo, text, until: Date.now() + seconds * 1000, restore })
}

/** 刚输入的新角色名：相册要过了撤销时间才创建，在那之前也能选到 */
export const newNames = ref<string[]>([])
export function remember(name: string) {
  newNames.value = [name, ...newNames.value.filter((n) => n !== name)]
  // 到时相册已经建好、出现在列表里，或者没有建成
  setTimeout(() => { newNames.value = newNames.value.filter((n) => n !== name) }, 60_000)
}

// ---- 页面切换 ----

const pages = ['review', 'duplicates', 'albums', 'tasks', 'settings'] as const
export type Page = (typeof pages)[number]
const read = (): Page => pages.find((p) => location.hash === `#/${p}`) ?? 'review'
export const page = ref<Page>(read())
addEventListener('hashchange', () => { page.value = read() })

// ---- 显示格式 ----

export const time = (s: number) => new Date(s * 1000).toLocaleString('zh-CN', { hour12: false, month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })
/** 飞牛给的拍摄时间形如 2026:12:13 19:43:04 */
export const taken = (s: string) => s.slice(0, 16).replace(/^(\d+):(\d+):/, '$1-$2-')
export const num = (n: number) => n.toLocaleString('zh-CN')

/** 向下取整到 0.1%，有差别的不显示成 100% */
const percent = (v: number, exact = false) => `${Math.min(Math.floor(v * 1000) / 10, exact ? 100 : 99.9)}%`
/** 与建议保留的那张相比有多像 */
export function likeness({ match: m }: DupPhoto) {
  if (!m) return '建议保留'
  if (m.kind === 'same') return `相似度 ${percent(m.score, true)}`
  if (m.overlap < 0.985) return `画面重合 ${percent(m.overlap)}，重合处 ${percent(m.score)} 相同`
  return `相似度 ${percent(m.score)}，局部不同`
}

/** 还要多久，如“约 27 分钟”；速度未知时为空 */
export function eta(photos: number, secondsEach: number) {
  const left = photos * secondsEach
  if (!left) return ''
  return left < 3600 ? `约 ${Math.max(1, Math.round(left / 60))} 分钟` : `约 ${(left / 3600).toFixed(1)} 小时`
}
export const range = (since: string | null, until: string | null) =>
  since && until ? `${since} 至 ${until}` : since ? `${since} 及以后` : until ? `${until} 及以前` : ''

export const phases: Record<string, string> = {
  disconnected: '未连接飞牛', syncing: '正在同步图库', references: '正在建立参考库', ranking: '正在重新比对',
  scanning: '正在识别', fingerprints: '正在查重：读取照片', comparing: '正在查重：比对画面', idle: '全部识别完成', paused: '已暂停', waiting: '等待运行时段', no_albums: '还没有选择角色相册',
}
export const phaseText = (t: Tasks | null) => (t && phases[t.phase]) || '正在启动'
/** 快捷键不应打断输入 */
export const typing = (e: KeyboardEvent) => e.ctrlKey || e.metaKey || e.altKey || e.isComposing
  || (e.target instanceof HTMLElement && !!e.target.closest('input, textarea, [contenteditable], .n-base-selection'))
