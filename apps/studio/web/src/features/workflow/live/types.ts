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
  session?: {
    connected: boolean
    pid: number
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
    source: 'catalog' | 'unknown' | 'opening'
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
