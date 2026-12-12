export interface Variant {
  actor: string
  id: string
  mode: string
  text: string
  profile: number
  pair: number
  errors: number
  margin: number
  active: number
  heard: string
  reason: string | null
  fit_ok: boolean
  fit: { ratio: number; heard: string } | null
}
interface Stats {
  profile: number | null
  stable: number | null
  n: number
  ok: number
  preferred_count: number
}
type Table = Record<string, Record<string, Stats>>
export interface ComparisonData {
  rows: Variant[]
  picks?: Record<string, string>
  stats: Table
  selection?: Table
}
export const roles: Record<string, string> = {
  VC_RM: 'Рики',
  LC_AA: 'Колби',
  LC_BB: 'Харви',
  VC_MR: 'VC · MR',
  LC_EE: 'LC · EE',
}
export const modes: Record<string, string> = {
  original: 'Оригинал',
  'vox/line': 'VoxCPM2 · реплика',
  'vox/fixed': 'VoxCPM2 · образец',
  'zonos/line': 'ZONOS3 · реплика',
  'zonos/fixed': 'ZONOS3 · образец',
  'qwen/line': 'Qwen3-TTS 0.6B · реплика',
  'qwen/fixed': 'Qwen3-TTS 0.6B · образец',
}
export const percent = (n?: number | null) =>
  n == null ? '—' : (n * 100).toLocaleString('ru-RU', { maximumFractionDigits: 1 }) + '%'

// Kept in sync with comparison/report.rs: a preferred voice also passes the same quality gates.
export function preferred(
  row: Pick<Variant, 'mode' | 'fit' | 'fit_ok' | 'margin' | 'errors'> | undefined,
  fallback?: string,
) {
  return row?.fit_ok &&
    row.fit &&
    row.errors === 0 &&
    row.margin > 0 &&
    row.fit.ratio >= 0.8 &&
    row.fit.ratio <= 1.25
    ? row.mode
    : fallback
}
