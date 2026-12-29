// 与后端接口一一对应的类型和请求函数

export interface NasStatus { state: 'none' | 'ok' | 'expired'; url: string | null; cert_sha256: string | null }
export interface State {
  version: string
  has_password: boolean
  logged_in: boolean
  nas?: NasStatus
  enabled_albums?: number
}
export interface Group { album_id: number; name: string; count: number }
/** 没认出来的原因：和现有角色都不像、可能是实拍、人物太小、读不出图片 */
export type Why = 'other' | 'real' | 'small' | 'failed'
/** changes 是数据库改动过多少次，变了才需要重新核对列表 */
export interface Summary { changes: number; high: number; maybe: number; unknown: number; ignored: number; why: Partial<Record<Why, number>>; groups: Group[] }
export interface GroupPhoto { id: number; name: string; taken: string; distance: number; others: string | null }
export interface Candidate { album_id: number; name: string; distance: number }
export interface Box { x0: number; y0: number; x1: number; y1: number }
export interface Person { bbox: Box; candidates: Candidate[] }
export interface Photo { id: number; name: string; taken: string; people: Person[]; proposals: number[]; accepted: string[]; moved_from: string | null; why: Why }
/** 和手上的列表核对的结果：不在了的（编号）、还没有的、此外还有多少没给出来 */
export interface Rest { gone: number[]; left: number }
export interface Album {
  id: number; name: string; photo_count: number; enabled: boolean
  references: number; small: boolean
  /** 封面图片的地址，前面加 /api/，后面加 /尺寸 */
  cover: string | null
  /** 封面里只有一个人物时，它的位置：以缩略图的像素计，area 是占整张图的比例 */
  person: { bbox: Box; area: number } | null
}
/** 照片在哪里：已归类、确认了还没写入、已忽略、等用户决定、等着识别。每张只算在一处 */
export type Place = 'sorted' | 'writing' | 'ignored' | 'review' | 'new'
/** 日期范围内的照片。total 不含按设置跳过的 skipped；recognised 和 pending 只算需要识别的，用户自己归类的不需要 */
export interface Progress extends Record<Place, number> { total: number; skipped: number; recognised: number; pending: number }
export interface Tasks {
  phase: string; error: string | null; paused: boolean
  /** looked_at：上次扫描，包括只看有没有变化的；last_scan、next_scan：完整扫描。revision 变了表示扫描到了变化 */
  looked_at: number | null; last_scan: number | null; next_scan: number | null; revision: number
  photos: Progress; seconds_per_photo: number; references_pending: number; failed: number
  writes_queued: number; writes_failed: number; writes_stopped: string | null
  since: string | null; until: string | null
  removing: number; duplicates: DupProgress | null
}
export interface Write { id: number; photo_id: number; album: string | null; state: 'queued' | 'writing' | 'done' | 'failed'; error: string | null; at: number }
export interface Event { at: number; level: string; message: string }
export interface DupProgress { total: number; printed: number; compared: number; failed: number }
export type DupTier = 'same' | 'cropped' | 'different'
export interface DupSummary extends DupProgress {
  changes: number; enabled: boolean; min_similarity: number; inherit_albums: boolean; keep_one: boolean; groups: Record<DupTier, number>
  incomplete: boolean; removing: number; remove_error: string | null; phase: string; error: string | null
}
export interface DupPhoto {
  id: number; name: string; taken: string; kind: string; width: number; height: number; size: number
  camera: boolean; live: boolean; albums: string[]; match: { kind: DupTier; score: number; overlap: number } | null
}
/** 由好到差，第一张是建议保留的 */
export interface DupGroup { tier: DupTier; photos: DupPhoto[] }
export interface Settings {
  high: number; maybe: number; min_area: number; references: number; small_album: number
  scan_hours: number; window: [string, string] | null; threads: number; skip_camera: boolean; since: string | null; until: string | null; paused: boolean
  find_duplicates: boolean; min_similarity: number; inherit_albums: boolean; keep_one: boolean
  proxy: string; mirror: string
}
export interface Preview { photos: Progress; seconds_per_photo: number; duplicates: DupProgress & { groups: Record<DupTier, number> } }
export interface Update {
  current: string; configured: boolean; last_failure: unknown
  state: {
    available: { version: string; notes: string; needs_image: boolean } | null
    checked_at: number | null; check_error: string | null
    installing: boolean; progress: [number, number]; install_error: string | null
  }
}

export class ApiError extends Error {
  constructor(public status: number, message: string) { super(message) }
}

let onUnauthorized = () => {}
export function whenUnauthorized(f: () => void) { onUnauthorized = f }

export async function api<T = unknown>(method: 'GET' | 'POST' | 'PUT', path: string, body?: unknown): Promise<T> {
  const raw = body instanceof Blob
  let r: Response
  try {
    r = await fetch(`/api${path}`, {
      method,
      headers: body === undefined || raw ? {} : { 'content-type': 'application/json' },
      body: body === undefined ? undefined : raw ? body : JSON.stringify(body),
    })
  } catch {
    throw new ApiError(0, '连不上服务，请检查网络或稍后再试')
  }
  const text = await r.text()
  if (r.ok) return JSON.parse(text) as T
  if (r.status === 401) onUnauthorized()
  let message = `请求失败（${r.status}）`
  try { message = JSON.parse(text).error ?? message } catch { /* 不是 JSON，用默认提示 */ }
  throw new ApiError(r.status, message)
}

export const image = (id: number, size: 's' | 'm' | 'o') => `/api/photos/${id}/${size}`
