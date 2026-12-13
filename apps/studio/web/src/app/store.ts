import { create } from 'zustand'
import { api, message } from '@/shared/api'
import type { Change, Info, Job } from '@/shared/types'
import { autosave } from '@/features/draft/autosave'
import { catalog, readPreference } from '@/features/catalog/query'
import type { Studio } from './state'

let toastTimer: ReturnType<typeof setTimeout>
export function notice(text: string, error = false) {
  clearTimeout(toastTimer)
  useStudio.setState({ toast: { text, error } })
  toastTimer = setTimeout(() => useStudio.setState({ toast: null }), error ? 7500 : 3500)
}
export const report = (e: unknown) => notice(message(e), true)
export const useStudio = create<Studio>((set, get) => {
  let polling = false,
    lastCheck = 0,
    jobTicket = 0
  const loadJobs = async () => {
    const ticket = ++jobTicket
    const jobs = await api<Job[]>('jobs')
    if (ticket !== jobTicket) return []
    const finished = jobs.filter(
      (j) =>
        ['done', 'failed', 'cancelled'].includes(j.state) &&
        get().jobs.some((old) => old.key === j.key && old.state !== j.state),
    )
    set({ jobs, offline: false })
    return finished
  }
  const info = async () => {
    const data = await api<Info>('info')
    set({ info: data })
    return data
  }
  return {
    row: null,
    entry: null,
    take: null,
    info: null,
    jobs: [],
    rows: [],
    voices: {},
    filters: readPreference(),
    total: 0,
    offset: 0,
    loading: false,
    pendingId: null,
    draft: { actor: '', text: '', style: '', zonos_style: '', notes: '', star: false },
    settings: { trim: false, fit: true, normalize: true, offset: 0, gain: 0 },
    dialog: null,
    toast: null,
    dirty: false,
    saving: false,
    offline: false,
    remote: null,
    setDialog: (dialog) => set({ dialog }),
    setSettings: (patch) => set((s) => ({ settings: { ...s.settings, ...patch } })),
    setTake: (id) => set((s) => ({ take: s.entry?.takes.find((t) => t.id === id) ?? null })),
    ...autosave(set, get, notice),
    ...catalog(set, get),
    async init() {
      const data = await info()
      await Promise.all([get().search({}, 0, localStorage.getItem('line') || '', 'first'), loadJobs()])
      if (!get().row && data.initial) await get().select(data.initial)
    },
    async refresh() {
      await get().save()
      const { loading, search, offset, entry } = get()
      await Promise.all([
        info(),
        loadJobs(),
        !entry?.conflict && get().reload(),
        !loading && search({}, offset),
      ])
    },
    async hide(hidden, lineId) {
      const id = lineId ?? get().row?.id
      if (!id) return
      if (get().row?.id === id) await get().save()
      await api<boolean>('hide', { id, hidden })
      if (get().row?.id === id && !get().dirty && !get().entry?.conflict) await get().reload()
      const { filters, offset } = get()
      // Hiding and restoring both remove the line from the corresponding list.
      if (!get().loading && (lineId || hidden !== (filters.filter === 'hidden')))
        await get().search({}, offset, lineId ? '' : id, lineId ? undefined : 'first')
      notice(hidden ? 'Реплика скрыта из каталога и журнала пропусков' : 'Реплика снова в каталоге')
    },
    async poll() {
      if (polling) return
      polling = true
      try {
        const finished = await loadJobs()
        const s = get()
        if (finished.length) {
          const job = finished[0]
          notice(job.message || job.title, job.state === 'failed')
          if (
            !s.dirty &&
            !s.entry?.conflict &&
            !s.pendingId &&
            finished.some((j) => !j.line || j.line === s.row?.id)
          ) {
            const old = s.entry?.takes.length ?? 0
            await s.reload()
            if (get().row?.id === s.row?.id && (get().entry?.takes.length ?? 0) > old)
              get().setTake(job.winner ?? get().entry!.takes.at(-1)!.id)
          }
          if (!s.loading) await s.search({}, s.offset)
          await info()
        } else if (Date.now() - lastCheck > 6000) {
          lastCheck = Date.now()
          const id = s.row?.id
          if (id && s.info?.team.enabled) {
            const latest = await api<Change | null>('changes', { id })
            if (latest && get().row?.id === id && latest.id !== get().entry?.history.at(-1)?.id)
              set({ remote: latest })
          }
          const data = await info()
          if (
            get().filters.order === 'heard' &&
            data.story.heard !== s.info?.story.heard &&
            !get().loading
          )
            await get().search({}, get().offset)
        }
      } catch {
        set({ offline: true })
      } finally {
        polling = false
      }
    },
  }
})
