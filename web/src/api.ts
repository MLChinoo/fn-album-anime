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
export interface Summary { high: number; maybe: number; unknown: number; ignored: number; why: Partial<Record<Why, number>>; groups: Group[] }
export interface GroupPhoto { id: number; name: string; taken: string; distance: number; others: string | null }
export interface Candidate { album_id: number; name: string; distance: number }
export interface Box { x0: number; y0: number; x1: number; y1: number }
export interface Person { bbox: Box; candidates: Candidate[] }
export interface Photo { id: number; name: string; taken: string; people: Person[]; proposals: number[]; accepted: string[]; moved_from: string | null; why: Why }
export interface Album {
  id: number; name: string; photo_count: number; enabled: boolean
  references: number; small: boolean; cover: number | null
  /** 封面里的人物：位置以缩略图的像素计，area 是占整张图的比例 */
  person: { bbox: Box; area: number } | null
}
export interface Tasks {
  phase: string; error: string | null; paused: boolean; last_sync: number | null
  unsorted: number; pending: number; references_pending: number; failed: number
  writes_queued: number; writes_failed: number; writes_stopped: string | null
  since: string | null; until: string | null; seconds_per_photo: number
  removing: number; duplicates: DupProgress | null
}
export interface Write { id: number; photo_id: number; album: string | null; state: 'queued' | 'writing' | 'done' | 'failed'; error: string | null; at: number }
export interface Event { at: number; level: string; message: string }
export interface DupProgress { total: number; printed: number; compared: number; failed: number }
export type DupTier = 'same' | 'cropped' | 'different'
export interface DupSummary extends DupProgress {
  enabled: boolean; min_similarity: number; inherit_albums: boolean; keep_one: boolean; groups: Record<DupTier, number>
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
export interface Preview { unsorted: number; pending: number; seconds_per_photo: number; duplicates: DupProgress & { groups: Record<DupTier, number> } }
export interface Update {
  current: string; configured: boolean; rollback: string | null; last_failure: unknown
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
