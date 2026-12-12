import { api, message, token } from '@/shared/api'
import type { GetState, SetState } from '@/app/state'
import type { Draft, Change } from '@/shared/types'
type Saved = { revision: string; conflict: boolean; last?: Change; draft: Draft }

export function autosave(set: SetState, get: GetState, notify: (s: string, err?: boolean) => void) {
  let timer: ReturnType<typeof setTimeout> | undefined
  let work: Promise<void> | undefined
  const patchDraft = (patch: Partial<Draft>) => {
    const { row, info, entry } = get()
    if (!row || !entry || info?.team.me.role === 'reviewer' || entry.conflict) return
    set((s) => ({ draft: { ...s.draft, ...patch }, dirty: true }))
    clearTimeout(timer)
    timer = setTimeout(() => {
      save().catch((e) => notify(message(e), true))
    }, 480)
  }
  async function drain() {
    set({ saving: true })
    try {
      while (get().dirty) {
        const { row, entry, draft } = get()
        if (!row || !entry || entry.conflict)
          throw Error('Проверь правки в обсуждении и обнови реплику')
        const result = await api<Saved>('save', { id: row.id, draft, base: entry.revision })
        const after = get()
        if (after.row?.id !== row.id || !after.entry) return
        if (result.conflict) {
          // The server kept this version as a proposal. The other editor's text is never silently replaced.
          if (after.draft !== draft) continue
          set({ entry: { ...after.entry, conflict: true }, dirty: false, remote: result.last })
          throw Error('У коллеги уже есть правки. Твой вариант в обсуждении.')
        }
        const history = after.entry.history
        const last = result.last
        set({
          entry: {
            ...after.entry,
            revision: result.revision,
            draft,
            history: last && last.id !== history.at(-1)?.id ? [...history, last] : history,
          },
          dirty: after.draft !== draft,
          rows: after.rows.map((x) => (x.row.id === row.id ? { ...x, draft } : x)),
        })
      }
    } finally {
      set({ saving: false })
    }
  }
  function save(): Promise<void> {
    clearTimeout(timer)
    if (!work && get().dirty)
      work = drain().finally(() => {
        work = undefined
      })
    return work ?? Promise.resolve()
  }
  return { save, patchDraft }
}

export function keepDraft(get: GetState) {
  const { dirty, row, entry, draft } = get()
  if (dirty && row && entry && !entry.conflict)
    void fetch('/api', {
      method: 'POST',
      keepalive: true,
      headers: { 'X-Session': token(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ op: 'save', id: row.id, draft, base: entry.revision }),
    }).catch(() => {})
}
