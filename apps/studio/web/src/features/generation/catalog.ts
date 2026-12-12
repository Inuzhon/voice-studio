export const eleven = 'ElevenLabs'
export const router = 'OpenRouter'
export const fish = 'Fish Audio'
export const speechKit = 'Yandex SpeechKit'
export const providers = [eleven, router, fish, speechKit]

export interface Voice {
  id: string
  name: string
  wave?: string
}
export interface Model {
  id: string
  voices: string[]
  format: 'wav' | 'mp3'
}
export interface CloudChoice {
  provider: string
  model: string
  format: Model['format']
  voice: string
  preset?: string
}
export const presets = [
  { id: 'base', label: 'Базовый', stability: 50, similarity: 75 },
  { id: 'match', label: 'Сходство', stability: 50, similarity: 95 },
  { id: 'express', label: 'Свободный', stability: 30, similarity: 95 },
  { id: 'steady', label: 'Стабильный', stability: 75, similarity: 95 },
  { id: 'plain', label: 'Без подсказки', stability: 50, similarity: 95 },
]
export function presetFor(choice: CloudChoice | null) {
  return choice?.provider === eleven && choice.model === 'eleven_v4'
    ? presets.find((p) => p.id === choice.preset)
    : undefined
}
const gemini = ['Kore', 'Puck', 'Zephyr', 'Charon', 'Fenrir', 'Leda', 'Orus', 'Aoede']
const model = (id: string, voices: string[], format: Model['format'] = 'mp3'): Model => ({
  id,
  voices,
  format,
})
export const george = 'JBFqnCBsd6RMkjVDRZzb'
export const catalog: Record<string, Model[]> = {
  [eleven]: [
    'eleven_v3',
    'eleven_v4',
    'eleven_v4_turbo',
    'eleven_multilingual_v2',
    'eleven_flash_v2_5',
    'eleven_turbo_v2_5',
  ].map((id) => model(id, [george])),
  [router]: [
    model('google/gemini-3.1-flash-tts-preview', gemini, 'wav'),
    model('google/gemini-2.5-flash-tts', gemini, 'wav'),
    model('elevenlabs/eleven-v3', ['george', 'bella', 'sarah', 'adam', 'alice', 'brian']),
    model(
      'microsoft/mai-voice-2.1',
      ['Lev', 'Masha', 'Grant', 'Harper'].map((x) => 'ru-RU-' + x + ':MAI-Voice-2.1'),
    ),
    model('x-ai/grok-voice-tts-1.0', ['eve', 'ara', 'rex', 'sal', 'leo']),
  ],
  [fish]: ['s3-pro', 's2.1-pro', 's2-pro', 's1'].map((id) => model(id, [], 'wav')),
  [speechKit]: [model('v1', ['jane', 'filipp', 'ermil', 'zahar', 'omazh'])],
}

export const styles = ['Спокойно', 'Шёпот', 'Злость', 'Радость', 'Грусть', 'Страх']
export const moods: Record<string, string> = {
  angry: 'Злость',
  sad: 'Грусть',
  happy: 'Радость',
  surprised: 'Удивление',
  fearful: 'Страх',
  disgusted: 'Отвращение',
  neutral: 'Спокойствие',
  other: 'Смешанная эмоция',
  unknown: 'Не определено',
}
export const acting: Record<string, string> = {
  angry: 'Зло',
  shouts: 'Крик',
  nervous: 'Нервно',
  anxious: 'Тревожно',
  panicked: 'В панике',
  urgent: 'Торопливо',
  frustrated: 'Раздражённо',
  sarcastic: 'С сарказмом',
  scared: 'Испуганно',
  surprised: 'Удивлённо',
  whispers: 'Шёпотом',
  'out of breath': 'Запыхавшись',
  stern: 'Строго',
  calm: 'Спокойно',
  sad: 'Грустно',
  happy: 'Радостно',
  disgusted: 'С отвращением',
  annoyed: 'С досадой',
  curious: 'С интересом',
  friendly: 'Дружелюбно',
  serious: 'Серьёзно',
  tired: 'Устало',
  hesitant: 'Нерешительно',
  excited: 'В восторге',
  impatient: 'Нетерпеливо',
  playful: 'Игриво',
  relieved: 'С облегчением',
}

export function acceptsDirection(choice: CloudChoice | null) {
  return (
    choice?.provider === eleven &&
    ['eleven_v4', 'eleven_v4_turbo', 'eleven_v3'].includes(choice.model) &&
    presetFor(choice)?.id !== 'plain'
  )
}

export function directionFor(text: string, tag: string) {
  return tag ? '[' + tag + '] ' + text : text
}

export function consentText(choice: CloudChoice, texts: string[]) {
  if (!choice.voice.trim()) throw Error('Выбери голос')
  if (!texts.length || texts.some((t) => !t.trim() || [...t].length > 5000))
    throw Error('Проверь длину каждой фразы. Максимум 5000 символов.')
  const total = texts.reduce((n, t) => n + [...t].length, 0)
  const preset = presetFor(choice)
  return [
    choice.provider + ' · ' + choice.model,
    'Голос ' + choice.voice,
    preset
      ? preset.label + ' · стабильность ' + preset.stability + ' · сходство ' + preset.similarity
      : '',
    'Запросов — ' + texts.length + ', символов — ' + total + '. Возможна оплата по тарифу.',
    texts.length === 1 ? texts[0] : '',
    'Отправить текст для синтеза? Исходное аудио и профиль останутся на компьютере.',
  ]
    .filter(Boolean)
    .join('\n\n')
}
