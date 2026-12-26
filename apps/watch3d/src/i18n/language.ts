import { i18n } from '@lingui/core';
import { useLingui } from '@lingui/react';
import { messages as en } from '../locales/en-US/app.po';
import { messages as zh } from '../locales/zh-CN/app.po';
import { browserLocale, type Language, type Locale } from './locale.ts';

const key = 'watch3d:language';

function preference(): Language {
  try {
    const saved = localStorage.getItem(key);
    if (saved === 'zh-CN' || saved === 'en-US') return saved;
  } catch {
    // Some browsers deny third-party storage in the in-page player.
  }
  return 'auto';
}

let language = preference();

function activate() {
  const locale = browserLocale(language);
  document.documentElement.lang = locale;
  i18n.activate(locale);
  document.title = i18n._('Watch3D · 3D 沙盘观赛');
}

function setLanguage(next: Language) {
  language = next;
  try {
    if (next === 'auto') localStorage.removeItem(key);
    else localStorage.setItem(key, next);
  } catch {
    // Keep a session-only choice when persistence is unavailable.
  }
  activate();
}

export function useLanguage() {
  const { i18n } = useLingui();
  return { language, setLanguage, locale: i18n.locale as Locale };
}

export function startLanguage() {
  i18n.load({ 'zh-CN': zh, 'en-US': en });
  activate();
  window.addEventListener('languagechange', () => {
    if (language === 'auto') activate();
  });
  window.addEventListener('storage', event => {
    if (event.key === key || event.key === null) {
      language = preference();
      activate();
    }
  });
}
