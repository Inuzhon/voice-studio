import type { Voice } from '../catalog'

export interface Actor extends Voice {
  demo: boolean
  category?: string
  description?: string
  blob?: Blob
  score?: { percent: number; warning?: string }
}
export interface Created {
  id: string
  verification: boolean
}
export interface Quota {
  tier?: string
  limit?: number
  used?: number
  slots?: number
  instant?: boolean
}
