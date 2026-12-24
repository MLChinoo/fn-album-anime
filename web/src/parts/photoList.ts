import { computed, ref } from 'vue'
import { api, type Photo, type Why } from '../api'
import { useRun } from '../store'

const PAGE = 60

/** 等待处理的照片：分页读取，处理完的移出，撤销时放回原处 */
export function usePhotos(tier: string, why: Why | '') {
  const items = ref<Photo[]>([])
  const more = ref(true)
  const loading = ref(false)
  const picked = ref(new Set<number>())
  const index = ref(0)
  const photo = computed(() => items.value[index.value] as Photo | undefined)
  const go = (step: number) => { index.value = Math.min(Math.max(index.value + step, 0), Math.max(items.value.length - 1, 0)) }
  const { run } = useRun()

  /** 已处理的照片会从后端列表里消失，所以偏移量就是本地剩余的数量 */
  async function fetchMore() {
    if (loading.value || !more.value) return
    loading.value = true
    await run(async () => {
      const page = await api<Photo[]>('GET', `/review/photos?tier=${tier}&why=${why}&offset=${items.value.length}&limit=${PAGE}`)
      const have = new Set(items.value.map((p) => p.id))
      items.value.push(...page.filter((p) => !have.has(p.id)))
      more.value = page.length === PAGE
    })
    loading.value = false
  }

  /** 移出处理完的照片，返回的函数用来放回 */
  function remove(ids: number[]) {
    const gone = new Set(ids)
    const before = items.value
    const at = index.value
    items.value = before.filter((p) => !gone.has(p.id))
    index.value = Math.min(at, Math.max(items.value.length - 1, 0))
    picked.value = new Set([...picked.value].filter((id) => !gone.has(id)))
    return () => {
      const back = before.filter((p) => gone.has(p.id) && !items.value.some((x) => x.id === p.id))
      items.value.splice(Math.min(at, items.value.length), 0, ...back)
      index.value = Math.min(at, items.value.length - 1)
    }
  }
  return { items, more, loading, picked, index, photo, go, fetchMore, remove }
}
