export interface Place {
  chapter: number
  number: number
  group: string
  inferred: boolean
  scene: string
}
export interface Line {
  id: string
  wave: string
  stream: string
  label: string
  hint: string
  ru: string
  en: string
  archive: string
  bank: string
  container: string
  selector: string
  samples: number
  status: string
  story?: Place
}
export interface Draft {
  text: string
  style: string
  zonos_style: string
  actor: string
  notes: string
  star: boolean
}
export interface Settings {
  trim: boolean
  fit: boolean
  normalize: boolean
  offset: number
  gain: number
}
export interface Author {
  id: string
  name: string
  role: string
}
export interface Change {
  id: string
  author: Author
  time: number
  kind: string
  note: string
  target: string
  draft: Draft | null
  previous: Draft | null
}
export interface Metrics {
  samples: number
  peak: number
  rms: number
  lead_ms: number
  tail_ms: number
}
export interface Contour {
  duration_ms: number
  start_ms: number | null
  end_ms: number | null
  active_ms: number
  pauses: number
  pause_ms: number
  median_hz: number | null
  range_st: number | null
  range_db: number | null
  pitch: (number | null)[]
  energy: (number | null)[]
}
export interface ImportedTake {
  pack: string
  archive: string
  selector: string
  stream: string
  at: number
}
export interface Take {
  id: string
  source: string
  imported?: ImportedTake | null
  draft: Draft
  metrics: Metrics
  created: number
  raw_ms: number
  ratio: number
  gain: number
  offset: number
  series: string | null
  reference: string
  montage: { recipe: unknown; reports: unknown[]; digest: string } | null
  profile: {
    id: string
    name: string
    percent: number
    samples: number
    calibrated: number | null
    nearest: string | null
    margin: number | null
    warning: string | null
  } | null
  delivery: {
    original: Contour
    take: Contour
    timing: number
    contour: number | null
    dynamics: number | null
    mismatch_ms: number
  } | null
  transcript: {
    text: string
    exact: boolean
    words: { text: string; start: number; end: number }[]
    model: string
  } | null
  similarity: { cosine: number; second: number | null; active_ms: number; version: string } | null
}
export interface TrashItem {
  id: string
  source: string
  created: number
  text: string
}
export interface Entry {
  history: Change[]
  draft: Draft
  takes: Take[]
  selected: string | null
  trash: TrashItem[]
  ranks: number[]
  revision: string
  conflict?: boolean
  published?: string | null
  hidden?: boolean
}
export interface Speaker {
  name: string
  source: 'assigned' | 'profile' | 'guess' | 'uncertain'
  reference: boolean
  percent: number | null
  margin: number | null
  active_ms: number | null
}
export type Roster = Record<string, { assigned: number; examples: number; guessed: number }>
export interface ListItem {
  speaker?: Speaker | null
  row: Line
  draft: Draft | null
  ready: boolean
  takes: number
  best: number | null
  published?: boolean
  hidden?: boolean
}
export interface Job {
  winner: string | null
  key: string
  line: string
  title: string
  state: string
  message: string
  path: string | null
  created: number
  stoppable: boolean
  priority?: number
  attempts?: number
  stop_requested: boolean
}
export interface Info {
  published?: { lines: number; scenes: number; errors: number }
  total: number
  unique: number
  banks: string[]
  initial: string
  root: string | null
  runtime?: 'VODKA' | 'VIctory'
  free: number
  packages: Record<string, number>
  takes: number
  recognition: boolean
  models: Record<string, string>
  story: {
    groups: (Place & { total: number; single: number })[]
    mapped: number
    direct: number
    heard: number
  }
  team: { enabled: boolean; me: Author; port: number }
  providers?: Record<string, boolean>
  missingModels?: number
  leads?: boolean
  pilot?: boolean
  comparison: boolean
}
