import type { Filters, GetState, SetState } from '@/app/state'
import type { Line, Entry, ListItem } from '@/shared/types'
import { api } from '@/shared/api'
export const clean = (text: string) =>
  text
    .replace(/~[^~]*~/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
export const defaults: Filters = {
  police: '',
  voice: '',
  voiceKind: '',
  undubbed: false,
  chapter: '',
  group: '',
  order: 'story',
  direct: false,
  query: '',
  filter: 'single',
  bank: '',
}
export const readPreference = (): Filters => {
  try {
    const { order, chapter, direct, group } = JSON.parse(localStorage.getItem('voiceStory') || '{}')
    if (['story', 'catalog', 'heard'].includes(order))
      return { ...defaults, order, chapter: chapter || '', direct: !!direct, group: group || '' }
  } catch {
    /* No saved view. */
  }
  return defaults
}
type Selection = {
  row: Line
  entry: Entry
  trash: Entry['trash']
  ranks: number[]
  revision: string
  published?: string | null
}
type Page = {
  rows: ListItem[]
  count: number
  offset: number
  voices?: import('@/shared/types').Roster
}
export function catalog(set: SetState, get: GetState) {
  let searchTicket = 0,
    selectionTicket = 0
  async function select(id: string, keep = false) {
    const ticket = ++selectionTicket
    if (!keep) set({ pendingId: id })
    try {
      while (ticket === selectionTicket) {
        await get().save()
        if (ticket !== selectionTicket) return
        const snapshot = get().draft
        const data = await api<Selection>('line', { id })
        if (ticket !== selectionTicket) return
        if (get().dirty || get().draft !== snapshot) continue
        const { row, entry, trash, ranks, revision } = data
        const old = get().take
        const take =
          (keep && old ? entry.takes.find((t) => t.id === old.id) : null) ??
          entry.takes.find((t) => t.id === entry.selected) ??
          entry.takes.find((t) => t.id === data.published) ??
          entry.takes.at(-1) ??
          null
        set({
          row,
          entry: {
            ...entry,
            history: entry.history ?? [],
            trash,
            ranks,
            revision,
            published: data.published,
          },
          take,
          draft: entry.draft,
          dirty: false,
          remote: null,
        })
        localStorage.setItem('line', row.id)
        return
      }
    } finally {
      if (ticket === selectionTicket) set({ pendingId: null })
    }
  }
  async function search(
    patch: Partial<Filters> = {},
    offset = 0,
    anchor = '',
    focus?: 'first' | 'last',
  ): Promise<void> {
    const ticket = ++searchTicket
    const filters = { ...get().filters, ...patch }
    set({ filters, loading: true })
    try {
      const data = await api<Page>('list', { ...filters, offset, anchor })
      if (ticket !== searchTicket) return
      if (!data.rows.length && offset > 0 && data.count)
        return await search({}, Math.floor((data.count - 1) / 70) * 70)
      set({ rows: data.rows, offset: data.offset, total: data.count, voices: data.voices ?? {} })
      const { group, chapter, order, direct } = filters
      localStorage.setItem('voiceStory', JSON.stringify({ group, chapter, order, direct }))
      if (focus && data.rows.length) {
        const target =
          data.rows.find((x) => x.row.id === anchor) ?? data.rows.at(focus === 'last' ? -1 : 0)!
        if (target.row.id !== get().row?.id) await select(target.row.id)
      }
    } finally {
      if (ticket === searchTicket) set({ loading: false })
    }
  }
  return {
    search,
    select: (id: string) => select(id),
    reload: async () => {
      const { row, pendingId } = get()
      if (row && !pendingId) await select(row.id, true)
    },
  }
}
