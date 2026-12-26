/// <reference path="./messages.d.ts" />
import { i18n } from '@lingui/core';
import { messages as en } from '../locales/en-US/panel.po';
import { messages as zh } from '../locales/zh-CN/panel.po';
import { browserLocale } from './locale.ts';

// Only the Watch3D frame can read its preferences. Use the browser language
// for the launch control until the frame reports its actual locale.
i18n.load({ 'zh-CN': zh, 'en-US': en });
i18n.activate(browserLocale());
