// After pnpm build, pass a local competitive .dem with the map assets available.
import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { preview } from 'vite';
import { chromium } from 'playwright-core';

const demo = process.argv[2];
assert.ok(demo, 'Usage: node scripts/check-tactical.mjs <match.dem>');
const server = await preview({ preview: { host: '127.0.0.1', port: 0 } });
const browser = await chromium.launch({ channel: 'chrome', args: ['--enable-gpu'] });
try {
  const errors = [];
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 850 } });
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => {
    if (/GPUValidationError|GPUDeviceLost/.test(message.text())) errors.push(message.text());
  });
  const button = name => page.getByRole('button', { name, exact: true });
  await page.goto(server.resolvedUrls.local[0], { waitUntil: 'domcontentloaded' });
  await page.locator('.open-demo input').setInputFiles(resolve(demo));
  const bar = page.locator('.watch-progress input');
  await bar.waitFor({ timeout: 60000 });
  await button('暂停').click();
  await page.locator('.tactical-export button:enabled').first().waitFor({ timeout: 90000 });

  // The decoder only runs a few seconds ahead of the playhead. Walk its
  // buffered end until an opening kill is available, without using app hooks.
  const query = page.getByRole('combobox');
  let found = false;
  for (let i = 0; i < 25; i++) {
    const last = Number(await bar.getAttribute('max'));
    await bar.press('End');
    await page.waitForFunction(t => Number(document.querySelector('.watch-progress input').max) > t, last);
    await page.keyboard.press('/');
    await query.fill('击杀');
    if (await page.getByRole('option').count()) {
      const before = Number(await bar.inputValue());
      await query.press('Enter');
      assert.ok(Number(await bar.inputValue()) < before);
      await page.locator('.tactical-selection').waitFor();
      found = true;
      break;
    }
    await query.press('Escape');
  }
  assert.ok(found, 'Use a competitive demo with a kill in the first five minutes');
  await button('升高剖切面').click();
  assert.equal(await page.locator('.cut-height input').inputValue(), '6');
  await button('恢复默认剖切高度').click();
  assert.equal(await page.locator('.cut-height input').inputValue(), '5.9');
  await page.keyboard.press('h');
  await page.locator('[data-clean]').waitFor();
  assert.ok(await bar.isHidden());
  const downloaded = page.waitForEvent('download');
  await button('保存战术图').click();
  const png = await downloaded;
  assert.match(png.suggestedFilename(), /-r\d+-\d+\.png$/);
  assert.equal(await png.failure(), null);
  await page.keyboard.press('Escape');
  await bar.waitFor();
  await button('取消选中').click();
  await page.setViewportSize({ width: 390, height: 844 });
  const cut = await page.locator('.cut-height').boundingBox();
  assert.ok(cut.width > cut.height && cut.y + cut.height < (await bar.boundingBox()).y);
  await bar.press('Home');
  await page.locator('.locale-switch').click();
  await button('English').click();
  await button('Save tactical map').waitFor();
  assert.deepEqual(errors, []);
  console.log('PASS player search, kill replay, cutaway, focus, PNG, portrait and language change');
} finally {
  await browser.close();
  await server.close();
}
