import { computed, ref, watch } from 'vue'
import { api, type Photo, type Rest, type Why } from '../api'
import { store, useRun } from '../store'

const PAGE = 60

/**
 * 等待处理的照片：分页读取，处理完的移出，撤销时放回原处。
 * 停在这一页时新来的接在最后，不打乱正在看的和已经选中的。
 */
export function usePhotos(tier: string, why: Why | '') {
  const items = ref<Photo[]>([])
  /** 还有多少张没读 */
  const left = ref(0)
  const loading = ref(false)
  const picked = ref(new Set<number>())
  const index = ref(0)
  const photo = computed(() => items.value[index.value] as Photo | undefined)
  const go = (step: number) => { index.value = Math.min(Math.max(index.value + step, 0), Math.max(items.value.length - 1, 0)) }
  /** 图片墙，还是逐张看。未识别的照片多，先在图片墙上成批挑出不用管的 */
  const wall = ref(tier !== 'maybe')
  const { run } = useRun()

  // ---- 和后端保持一致 ----
  const late = new Set<number>()
  /** 全部显示出来以后，又新来了多少张 */
  const added = computed(() => items.value.filter((p) => late.has(p.id)).length)
  let asked = 0
  /** 核对到了哪次改动 */
  let seen: number | undefined

  /** 核对：别处处理完的去掉，还没有的接上最多 limit 张。all 表示正在看的那张也可以去掉 */
  async function check(limit: number, all = false) {
    const ticket = ++asked
    const whole = !left.value && items.value.length > 0
    seen = store.summary?.changes
    try {
      const r = await api<Rest & { photos: Photo[] }>('POST', '/review/photos', { tier, why, have: items.value.map((p) => p.id), limit })
      if (ticket !== asked) return
      const gone = new Set(r.gone)
      // 正在看的先留着，免得突然换了一张用户没注意；翻走以后再去掉
      if (!all && !wall.value && photo.value && gone.delete(photo.value.id)) seen = undefined
      if (gone.size) drop(gone)
      const have = new Set(items.value.map((p) => p.id))
      const fresh = r.photos.filter((p) => !have.has(p.id))
      if (whole) for (const p of fresh) late.add(p.id)
      items.value.push(...fresh)
      left.value = r.left
    } catch (e) {
      if (ticket === asked) seen = undefined
      throw e
    }
  }
  /** 接着往下读 */
  async function fetchMore() {
    if (loading.value || (items.value.length && !left.value)) return
    loading.value = true
    await run(() => check(PAGE))
    loading.value = false
  }
  /** 快看完了，或图片墙上已经全部显示：新来的直接接上。太多时等翻到最后再读 */
  const near = () => (wall.value ? !left.value && items.value.length < 2 * PAGE : items.value.length - index.value < 10)
  watch(() => store.summary, (s) => {
    if (s && s.changes !== seen && !loading.value) check(near() ? PAGE : 0).catch(() => {}) // 断线由顶部横幅提示
  })

  function drop(gone: Set<number>) {
    const at = items.value.slice(0, index.value).filter((p) => !gone.has(p.id)).length
    items.value = items.value.filter((p) => !gone.has(p.id))
    index.value = Math.min(at, Math.max(items.value.length - 1, 0))
    picked.value = new Set([...picked.value].filter((id) => !gone.has(id)))
  }
  /** 移出处理完的照片，返回的函数用来放回 */
  function remove(ids: number[]) {
    const gone = new Set(ids)
    const before = items.value
    const at = index.value
    drop(gone)
    return () => {
      const back = before.filter((p) => gone.has(p.id) && !items.value.some((x) => x.id === p.id))
      items.value.splice(Math.min(at, items.value.length), 0, ...back)
      index.value = Math.min(at, items.value.length - 1)
    }
  }
  return { items, left, added, loading, picked, index, photo, wall, go, check, fetchMore, remove }
}
