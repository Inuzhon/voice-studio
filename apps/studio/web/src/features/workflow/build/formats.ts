export const formats = [
  {
    key: 'vodka',
    label: 'VODKA',
    install:
      'Нужна сборка с victory-mods. Перенеси папку с model.json в mods/models профиля VODKA, включи пакет и перезапусти игру.',
  },
  {
    key: 'victory',
    label: 'VIctory',
    install:
      'Перенеси папку с model.json в mods/models активного профиля и включи пакет через F1 → Mods.',
  },
  {
    key: 'overlay',
    label: 'Mandy / Kuma',
    install:
      'Передай путь к папке overlay через параметр --overlay при запуске gta6rt. Переменная LEONIDA_WRITE_DIR имеет приоритет.',
  },
  {
    key: 'game',
    label: 'Ravana / LARP / ReVIctory',
    install: 'Перенеси изменённый архив из Game в отдельную полную копию игры с сохранением пути.',
  },
  {
    key: 'vise',
    label: 'VISE VFS · эксперимент',
    install:
      'Нужны vise-vfs.asi и allow_rpf_overrides=true. Перенеси g/ в mods_dir VISE и проверь чтение архива через g:/ в vise.log.',
  },
  {
    key: 'portable',
    label: 'Переносной VVP',
    install: 'Получатель сможет выбрать формат через voice-pack.exe. Нужна чистая игра той же версии.',
  },
] as const

export type Format = (typeof formats)[number]['key']
export type Source = { archive: string; previous?: string; count?: number }

export function sources(packages: Record<string, number>, saved: Record<string, string>): Source[] {
  return [
    ...Object.entries(packages)
      .filter(([, count]) => count > 0)
      .map(([archive, count]) => ({ archive, count })),
    ...Object.entries(saved)
      .sort(([a], [b]) => b.localeCompare(a))
      .map(([previous, archive]) => ({ archive, previous })),
  ]
}

export function destination(format: Format, archive: string) {
  switch (format) {
    case 'portable':
      return 'voice.vvp + voice-pack.exe'
    case 'vodka':
    case 'victory':
      return 'model.json + ' + archive.split('/').pop()
    case 'overlay':
      return 'overlay/' + archive
    case 'vise':
      return 'mods/g/' + archive
    case 'game':
      return 'Game/' + archive
  }
}

export function spaceHint(format: Format, source: Source) {
  if (format === 'portable' && source.previous)
    return 'Понадобится место под различия и утилиту сборки.'
  const estimate = source.archive === 'audio.rpf' ? 27 : 19
  return (
    'Копия RPF займёт около ' +
    estimate +
    ' ГиБ' +
    (format === 'portable' ? ' временно. Понадобится место и под различия.' : '.')
  )
}

export function buildRequest({ archive, previous }: Source, format: Format, full: boolean) {
  if (previous && !full) throw Error('Для проверки AWC выбери принятые дубли проекта.')
  return { archive, ...(previous ? { previous } : {}), format, full }
}
