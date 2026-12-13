export interface GameEvent {
  id: string
  at_ms: number
  seq: number
  replaced: boolean
  label: string | null
  scene?: string
  text?: string
}
export interface GameEvents {
  waiting?: number
  publishedTotal?: number
  missingRevision?: string
  catalogLines?: number
  globalIndex?:
    { error: true } | { covered: number; eligible: number; anchors: number; hash: string } | null
  session?: {
    connected: boolean
    pid: number
    session_ms?: number | null
    global_lines?: number | null
    global_pairs?: number | null
    misses: number
    mono: number
    dual: number
    stereo: number
    dub_frames: number
    anchors: number
    last_miss: string | null
    text?: string
    label?: string
  }
  last: GameEvent | null
  marked: GameEvent | null
  eventError: boolean
}
export interface LiveStatus extends GameEvents {
  revision: string
  tracked: number
  published: number
  watching: boolean
  indexed: boolean
  active: string | null
  selected: string | null
}
export interface MissLog {
  selection?: Record<string, { pick: boolean; recognize: boolean } | null>
  selected: number
  discovery?: string
  builds?: Array<{ id: string; total: number; at_ms: number; failed: boolean; table?: boolean }>
  buildError?: boolean
  buildMissing?: boolean
  buildPublished?: number | null
  sessions: Array<{ pid: number; session_ms: number; total: number; at_ms: number; builds?: string[] }>
  offset: number
  limit: number
  matched: number
  total: number
  unique: number
  remaining: number
  skipped: number
  sceneError: boolean
  resolved: string[]
  items: Array<{
    id: string
    at_ms: number
    count: number
    builds?: Array<{ id: string; count: number; at_ms: number }>
    inBuild?: boolean
    inLive?: boolean
    source: 'catalog' | 'unknown' | 'opening'
    group: string
    pickedBy?: string | null
    speaker?: string
    en?: string
    playable?: boolean
    recognition?: 'available' | 'pending'
    label?: string
    text?: string
  }>
}
export const actions = {
  watch: 'Реплика отслеживается',
  collect: 'Готовые индексы добавлены',
  publish: 'Дубль опубликован для игры',
  remove: 'Оригинал восстановлен',
}

export function canPublish(status: LiveStatus, single: boolean, takeId?: string) {
  return single && Boolean(takeId && status.selected === takeId)
}
