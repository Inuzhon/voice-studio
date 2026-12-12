import { createStore } from 'zustand/vanilla'
export type Lane = 'A' | 'B'
type Cue = { take: string; seconds: number } | { pause: true }
export const cues = createStore<Cue>(() => ({ pause: true }))
export const auditionWord = (take: string, start: number) =>
  cues.setState({ take, seconds: Math.max(0, start - 0.08) }, true)
export const pauseDeck = () => cues.setState({ pause: true }, true)
