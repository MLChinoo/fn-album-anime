import { onMounted, onUnmounted, reactive, ref, shallowReactive, shallowRef, toValue, type Directive, type MaybeRefOrGetter } from 'vue'
import { api, ApiError, whenUnauthorized, type Album, type Progress, type State, type Summary, type Tasks } from './api'

export const store = reactive({
  state: null as State | null,
  offline: false,
  summary: null as Summary | null,
  tasks: null as Tasks | null,
})

export async function refreshState() {
  try {
    const s = await api<State>('GET', '/state')
    // 版本变了，载入对应的网页
    if (store.state && store.state.version !== s.version) location.reload()
    store.state = s
    store.offline = false
  } catch (e) {
    store.offline = e instanceof ApiError && (e.status === 0 || e.status >= 500)
  }
}
whenUnauthorized(() => void refreshState())

let [asked, shown] = [0, 0]
export async function refreshSummary() {
  const n = ++asked
  const s = await api<Summary>('GET', '/review')
  if (n > shown) [shown, store.summary] = [n, s] // 先问的可能后到，不能盖掉新的
}
export async function refreshTasks() { store.tasks = await api<Tasks>('GET', '/tasks') }
/** 全部相册：名字、封面和头像都取自这里 */
export const albums = shallowRef<Album[]>([])
export async function refreshAlbums() { albums.value = await api<Album[]>('GET', '/albums') }

/** 立即执行一次，之后每隔一段时间重复；页面不可见时暂停，离开时停止。 */
export function usePoll(f: () => Promise<unknown>, seconds: MaybeRefOrGetter<number>) {
  let timer = 0
  let stopped = false
  const run = async () => {
    clearTimeout(timer)
    if (!document.hidden) await f().catch(() => {}) // 断线由顶部横幅提示
    if (!stopped) timer = window.setTimeout(run, toValue(seconds) * 1000)
  }
  const visible = () => { if (!document.hidden) void run() }
  document.addEventListener('visibilitychange', visible)
  onUnmounted(() => { stopped = true; clearTimeout(timer); document.removeEventListener('visibilitychange', visible) })
  void run()
  return run
}

// ---- 提示 ----

export interface Notice { id: number; kind: 'done' | 'warn' | 'error'; text: string }
export const notices = ref<Notice[]>([])
/** 提示显示在哪里：开着弹窗时，只有弹窗里的东西看得到、点得到 */
export const hosts = shallowReactive<Element[]>([])
let serial = 0
/** 显示一条提示，过几秒自动收起。返回的函数用来提前收起 */
export function notify(text: string, kind: Notice['kind'] = 'done') {
  const id = ++serial
  const hide = () => { notices.value = notices.value.filter((n) => n.id !== id) }
  notices.value.push({ id, kind, text })
  setTimeout(hide, kind === 'error' ? 6000 : 3000)
  return hide
}
export const complain = (e: unknown) => notify(e instanceof Error ? e.message : String(e), 'error')

/** 执行用户操作：防止重复点击，出错时提示。失败返回 undefined。 */
export function useRun() {
  const busy = ref(false)
  let retract = () => {}
  async function run<T>(f: () => Promise<T>, success?: string): Promise<T | undefined> {
    if (busy.value) return
    busy.value = true
    retract() // 重试时收起上一次的错误
    try {
      const r = await f()
      if (success) notify(success)
      return r
    } catch (e) {
      retract = complain(e)
    } finally {
      busy.value = false
    }
  }
  return { run, busy }
}

// ---- 窗口和键盘 ----

const narrow = matchMedia('(max-width: 719px)')
/** 窄屏，排成手机的样子 */
export const phone = ref(narrow.matches)
narrow.addEventListener('change', () => { phone.value = narrow.matches })

/** 正在输入或用了组合键，快捷键不应打断 */
const typing = (e: KeyboardEvent) => e.ctrlKey || e.metaKey || e.altKey || e.isComposing
  || (e.target instanceof HTMLElement && !!e.target.closest('input:not([type="checkbox"]), textarea, select, [contenteditable]'))
/** 快捷键，组件显示期间有效 */
export function useKeys(f: (e: KeyboardEvent) => void) {
  const key = (e: KeyboardEvent) => { if (!typing(e)) f(e) }
  onMounted(() => addEventListener('keydown', key))
  onUnmounted(() => removeEventListener('keydown', key))
}
/** 出现时就能直接输入。网页打开以后才出现的输入框，浏览器不理会 autofocus */
export const vFocus: Directive<HTMLElement, boolean | undefined> = { mounted: (el, { value }) => { if (value !== false) el.focus() } }
/** 用方向键在排成网格的按钮之间移动 */
export function moveFocus(e: KeyboardEvent, all: HTMLElement[]) {
  if (!e.key.startsWith('Arrow') || !all.length) return
  const at = all.indexOf(document.activeElement as HTMLElement)
  const top = all[0].getBoundingClientRect().top
  const columns = all.filter((t) => t.getBoundingClientRect().top === top).length
  const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -columns, ArrowDown: columns }[e.key]!
  e.preventDefault()
  all[at < 0 ? 0 : Math.min(Math.max(at + step, 0), all.length - 1)].focus()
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
/** 编号至少两位，如 07 */
export const pad = (n: number) => String(n).padStart(2, '0')

/** 还要多久，如“约 27 分钟”；速度未知时为空 */
export function eta(photos: number, secondsEach: number) {
  const left = photos * secondsEach
  if (!left) return ''
  return left < 3600 ? `约 ${Math.max(1, Math.round(left / 60))} 分钟` : `约 ${(left / 3600).toFixed(1)} 小时`
}
export const range = (since: string | null, until: string | null) =>
  since && until ? `${since} 至 ${until}` : since ? `${since} 及以后` : until ? `${until} 及以前` : ''

/** 范围内一共多少张。换行时不拆开“共 1,890 张” */
export const scope = ({ total, skipped }: Progress) =>
  `共\u00a0${num(total)}\u00a0张${skipped ? `，另有\u00a0${num(skipped)}\u00a0张 HEIC、RAW 按设置跳过` : ''}。`

export const phases: Record<string, string> = {
  disconnected: '未连接飞牛', scanning: '正在扫描图库', references: '正在建立参考库', ranking: '正在重新比对',
  recognising: '正在识别', fingerprints: '正在查重：读取照片', comparing: '正在查重：比对画面', idle: '扫描和识别已完成', paused: '识别已暂停', waiting: '等待识别时段', no_albums: '还没有选择角色相册',
}
export const phaseText = (t: Tasks | null) => (t && phases[t.phase]) || '正在启动'
