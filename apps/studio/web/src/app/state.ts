import type { Change, Draft, Entry, Info, Job, Line, ListItem, Settings, Take } from '@/shared/types'
export interface Filters {
  police: string
  voice: string
  voiceKind: string
  undubbed: boolean
  order: string
  chapter: string
  group: string
  direct: boolean
  filter: string
  bank: string
  query: string
}
export interface Studio {
  voices: import('@/shared/types').Roster
  info: Info | null
  row: Line | null
  entry: Entry | null
  take: Take | null
  draft: Draft
  settings: Settings
  jobs: Job[]
  rows: ListItem[]
  filters: Filters
  total: number
  offset: number
  loading: boolean
  pendingId: string | null
  dialog: string | null
  toast: { text: string; error: boolean } | null
  dirty: boolean
  remote: Change | null
  saving: boolean
  offline: boolean
  setDialog: (value: string | null) => void
  setTake: (id: string | null) => void
  setSettings: (patch: Partial<Settings>) => void
  patchDraft: (patch: Partial<Draft>) => void
  save: () => Promise<void>
  refresh: () => Promise<void>
  select: (id: string) => Promise<void>
  reload: () => Promise<void>
  hide: (hidden: boolean, lineId?: string) => Promise<void>
  search: (
    filters?: Partial<Filters>,
    offset?: number,
    anchor?: string,
    focus?: 'first' | 'last',
  ) => Promise<void>
  init: () => Promise<void>
  poll: () => Promise<void>
}
export type SetState = (patch: Partial<Studio> | ((s: Studio) => Partial<Studio>)) => void
export type GetState = () => Studio
