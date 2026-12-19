import { i18n } from '@lingui/core';

export type AppLocale = 'zh-CN' | 'en-US';

const SOURCE_LOCALE: AppLocale = 'zh-CN';

export async function activateAppLocale(locale: string): Promise<AppLocale> {
  if (locale !== 'en-US') {
    const { messages } = await import('../locales/zh-CN/messages');
    i18n.loadAndActivate({ locale: SOURCE_LOCALE, messages });
    return SOURCE_LOCALE;
  }

  const { messages } = await import('../locales/en-US/messages');
  i18n.loadAndActivate({ locale: 'en-US', messages });
  return 'en-US';
}
