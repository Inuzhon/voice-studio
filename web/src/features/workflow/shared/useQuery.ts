import { useCallback, useEffect, useState } from 'react'

// Replies that belong to a different line or a closed panel are ignored.
export function useQuery<T>(load: () => Promise<T>) {
  const [result, setResult] = useState<{ load: () => Promise<T>; data?: T; error?: string }>()
  const [revision, setRevision] = useState(0)
  const reload = useCallback(() => setRevision((n) => n + 1), [])
  useEffect(() => {
    let current = true
    void load().then(
      (data) => {
        if (current) setResult({ load, data })
      },
      (reason) => {
        if (current) setResult({ load, error: String(reason) })
      },
    )
    return () => {
      current = false
    }
  }, [load, revision])
  const latest = result?.load === load ? result : null
  return { data: latest?.data, error: latest?.error, reload }
}
