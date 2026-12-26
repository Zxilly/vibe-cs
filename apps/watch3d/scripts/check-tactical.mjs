// After pnpm build, pass a local competitive .dem with the map assets available.
import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { preview } from 'vite';
import { chromium } from 'playwright-core';
import { skinnedGlb } from '../tests/fixtures/skinnedGlb.mjs';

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
  await page.locator('.tactical-export button:enabled').first().waitFor({ timeout: 300000 });

  const seek = async seconds => {
    const start = Number(await bar.getAttribute('min'));
    await bar.fill(String(start + seconds));
    await page.locator('.scrub-pending').waitFor({ state: 'hidden', timeout: 45000 });
    assert.ok(Math.abs(Number(await bar.inputValue()) - start - seconds) < 0.1);
  };
  await bar.focus();
  await page.keyboard.press('v');
  await page.locator('.pov-hud').waitFor();
  await page.locator('[data-clean] .pov-player').waitFor();
  assert.ok(await bar.isHidden());
  await page.mouse.click(720, 420);
  await bar.waitFor();
  await page.keyboard.press('2');
  assert.equal(await page.locator('.observer-slot[aria-keyshortcuts="2"]').getAttribute('aria-pressed'), 'true');
  await button('计分板').click();
  const row = page.locator('.scoreboard-player[aria-keyshortcuts="6"]');
  await row.click();
  assert.equal(await page.locator('.observer-slot[aria-keyshortcuts="6"]').getAttribute('aria-pressed'), 'true');
  await button('放大雷达').click();
  await button('缩小雷达').click();
  await button('第一人称模型').click();
  const attach = async file => page.locator('.rig-menu input[type=file]:not([webkitdirectory])').setInputFiles({
    name: file.name, mimeType: 'model/gltf-binary', buffer: Buffer.from(await file.arrayBuffer()),
  });
  await attach(skinnedGlb());
  const idle = page.locator('.rig-take select').first();
  await idle.waitFor();
  assert.equal(await idle.inputValue(), 'Armature|idle');
  const remember = page.getByRole('checkbox', { name: '在此设备上记住' });
  assert.ok(!await remember.isChecked());
  await button('应用模型').click();
  await page.locator('.rig-binding').waitFor();
  assert.equal(await page.locator('.rig-binding[data-saved]').count(), 0);
  await attach(skinnedGlb(['a', 'b', 'c']));
  await idle.waitFor();
  assert.ok(await button('应用模型').isDisabled());
  await idle.selectOption('b');
  const fire = page.locator('.rig-take select').nth(1);
  assert.ok(await fire.locator('option[value=b]').isDisabled());
  await fire.selectOption('a');
  await remember.check();
  await button('应用模型').click();
  await page.locator('.rig-binding[data-saved]').waitFor();
  assert.equal(await page.locator('.rig-binding small').textContent(), '待机 · 开火');
  await page.locator('.rig-binding button').first().click();
  await idle.waitFor();
  assert.ok(await remember.isChecked());
  assert.equal(await fire.inputValue(), 'a');
  await button('取消').click();
  await attach(skinnedGlb(['idle'], doc => { doc.images = [{ uri: 'texture.png' }]; }));
  await page.locator('.rig-menu [role="alert"]').waitFor();
  await page.locator('.rig-binding button').last().click();
  await page.locator('.rig-binding').waitFor({ state: 'detached' });
  assert.equal(await page.locator('.rig-binding').count(), 0);
  await page.keyboard.press('Escape');
  await page.keyboard.press('h');
  await page.locator('[data-clean] .pov-player').waitFor();
  assert.ok(await bar.isHidden());
  await page.keyboard.press('Escape');
  await page.keyboard.press('v');
  assert.ok(await page.locator('.pov-hud').isHidden());
  await button('0.25×').click();
  assert.equal(await button('0.25×').getAttribute('aria-pressed'), 'true');
  await button('1×').click();
  await seek(18);
  await button('后退 15 秒').click();
  assert.ok(Math.abs(Number(await bar.inputValue()) - Number(await bar.getAttribute('min')) - 3) < 0.1);
  await button('前进 5 秒').click();
  assert.ok(Math.abs(Number(await bar.inputValue()) - Number(await bar.getAttribute('min')) - 8) < 0.1);
  await page.locator('.scrub-round').first().waitFor({ timeout: 60000 });
  await seek(240);
  await seek(12);

  // Walk the first few minutes without using app hooks or revealing later kills.
  const query = page.getByRole('combobox');
  let found = false;
  for (let i = 1; i <= 15; i++) {
    await seek(i * 20);
    await page.keyboard.press('/');
    await query.fill('击杀');
    if (await page.getByRole('option').count()) {
      await query.press('Escape');
      await button('比赛事件').click();
      await page.locator('.is-history li').first().waitFor();
      await page.keyboard.press('Escape');
      await page.keyboard.press('/');
      await query.fill('击杀');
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
  await button('第一视角').click();
  await page.locator('.pov-player').waitFor();
  await page.locator('[data-clean] .pov-inventory').waitFor();
  // 720p spectator reference, with a one-pixel allowance for rounded grid tracks.
  await page.setViewportSize({ width: 1280, height: 720 });
  const checkBox = async (selector, reference) => {
    const box = await page.locator(selector).boundingBox();
    assert.ok(box, selector);
    for (const [key, value] of Object.entries(reference)) {
      assert.ok(Math.abs(box[key] - value) <= 1, `${selector} ${key} was ${box[key]}, expected ${value}`);
    }
  };
  await checkBox('.observer-radar canvas', { x: 4, y: 4, width: 212, height: 212 });
  await checkBox('.pov-player', { y: 655, height: 53 });
  await checkBox('.pov-emblem', { x: 617, y: 659, width: 46, height: 46 });
  await checkBox('.pov-hp', { x: 421, width: 47 });
  await checkBox('.pov-ammo', { x: 809, width: 101 });
  await page.setViewportSize({ width: 1440, height: 850 });
  await page.keyboard.press('h');
  await bar.waitFor();
  await page.locator('.input-hud').waitFor();
  await button('关闭按键面板').click();
  await button('沙盘显示选项').click();
  const view = page.getByRole('group', { name: '第一视角持枪' });
  for (const name of ['左手', '隐藏', '右手', '跟随选手']) {
    const hand = view.getByRole('button', { name, exact: true });
    await hand.click();
    assert.equal(await hand.getAttribute('aria-pressed'), 'true');
  }
  await button('按键').click();
  await page.keyboard.press('h');
  await page.locator('[data-clean] .pov-hud').waitFor();
  await page.keyboard.press('/');
  await page.locator('.tactical-search input:focus').waitFor();
  assert.ok(await view.isHidden());
  await query.press('Escape');
  await page.locator('.input-hud').waitFor();
  await page.keyboard.press('v');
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
  console.log('PASS demo index, skips, POV, HUD, saved rig, inputs, events, cutaway, focus, PNG, portrait and language change');
} finally {
  await browser.close();
  await server.close();
}
