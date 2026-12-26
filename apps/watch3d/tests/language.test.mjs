import assert from 'node:assert/strict';
import { test } from 'node:test';
import { resolveLocale } from '../src/i18n/locale.ts';

test('automatic language follows the first supported browser preference', () => {
  assert.equal(resolveLocale('auto', ['en-GB', 'zh-CN']), 'en-US');
  assert.equal(resolveLocale('auto', ['ja-JP', 'zh-Hant-TW', 'en-US']), 'zh-CN');
  assert.equal(resolveLocale('auto', ['ZH', 'en']), 'zh-CN');
  assert.equal(resolveLocale('auto', ['fr-FR']), 'en-US');
  assert.equal(resolveLocale('auto', []), 'en-US');
});

test('an explicit choice overrides browser preferences', () => {
  assert.equal(resolveLocale('zh-CN', ['en-US']), 'zh-CN');
  assert.equal(resolveLocale('en-US', ['zh-CN']), 'en-US');
});
