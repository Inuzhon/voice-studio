export interface Source {
  id?: string
  take?: string
  voice?: string
  note?: string
}
export interface Sample {
  label: string
  line: string
  source: Source
  hash: string
  ms: number
}
export interface Profile {
  id: string
  name: string
  state: string
  emotion: string
  revision: number
  samples: Sample[]
  pinned: number | null
  chosen: number
  loo: number[]
  calibration: { low: number; median: number; high: number; foreign?: number; warning?: string } | null
  nearest: [string, number][]
}
export const profileTitle = (p: Profile) => [p.name, p.state, p.emotion].filter(Boolean).join(' · ')
export const sourceId = (s: Source) => (s.voice ? 'v' + s.voice : s.id + '/' + (s.take || ''))
