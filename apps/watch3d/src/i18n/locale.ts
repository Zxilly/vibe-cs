export type Locale = 'zh-CN' | 'en-US';
export type Language = Locale | 'auto';

export function resolveLocale(language: Language, languages: readonly string[]): Locale {
  if (language !== 'auto') return language;
  for (const tag of languages) {
    if (/^zh(?:-|$)/i.test(tag)) return 'zh-CN';
    if (/^en(?:-|$)/i.test(tag)) return 'en-US';
  }
  return 'en-US';
}

export function browserLocale(language: Language = 'auto'): Locale {
  const browser = globalThis.navigator;
  return resolveLocale(language, browser?.languages?.length ? browser.languages : [browser?.language ?? '']);
}
