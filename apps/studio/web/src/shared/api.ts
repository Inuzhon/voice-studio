const local =
  typeof document === 'undefined'
    ? ''
    : document.querySelector<HTMLMetaElement>('meta[name=session]')?.content || ''
export const isLocal = !!local
export const token = () => local || sessionStorage.getItem('voice-invite') || ''
export function logout() {
  sessionStorage.removeItem('voice-invite')
  location.reload()
}
export async function login(code: string) {
  if (!/^[a-f0-9]{32}$/.test(code)) throw Error('Проверь код приглашения')
  sessionStorage.setItem('voice-invite', code)
  try {
    await api('info')
  } catch (e) {
    sessionStorage.removeItem('voice-invite')
    throw e
  }
}
const binary = new Set([
  'audio',
  'leadAudio',
  'pilotAudio',
  'compareAudio',
  'pauseAudio',
  'retakeAudio',
  'elevenPreview',
  'sceneAudio',
])
export async function api<T = unknown>(op: string, args: object = {}, file?: Blob): Promise<T> {
  const data = JSON.stringify({ ...args, op })
  const r = await fetch(file ? '/upload' : '/api', {
    method: 'POST',
    headers: {
      'X-Session': token(),
      'Content-Type': file ? 'application/octet-stream' : 'application/json',
    },
    body: file ? new Blob([data + '\n', file]) : data,
  })
  if (!r.ok) {
    const msg = (await r.json().catch(() => ({}))).error || 'Ошибка студии · ' + r.status
    if (!local && /приглашени/i.test(msg)) {
      sessionStorage.removeItem('voice-invite')
      window.dispatchEvent(new Event('session-expired'))
    }
    throw Error(msg)
  }
  if (binary.has(op)) return (await r.blob()) as T
  if (op === 'preview') return (await r.arrayBuffer()) as T
  return (await r.json()) as T
}
export const message = (e: unknown) => (e instanceof Error ? e.message : String(e))
