/** Offline Chrome smoke test. Use the built app and userscript with a controlled platform player. */
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { chromium } from 'playwright-core';
import { preview } from 'vite';

const script = readFileSync(new URL('../dist/watch3d-bridge.user.js', import.meta.url), 'utf8');
const browser = await chromium.launch({ channel: 'chrome', args: ['--enable-gpu'] });
const server = await preview({ preview: { host: '127.0.0.1', port: 0 } });
const app = 'http://127.0.0.1:' + server.httpServer.address().port;
const player = `<!doctype html><meta charset="utf-8">
<video id="preview"></video><div id="movie_player"><video id="movie" class="html5-main-video"></video></div>
<script>
  const media = document.getElementById('movie');
  for (const [key, value] of Object.entries({
    paused: true, duration: 43000, currentTime: 8, readyState: 4, playbackRate: 1.5,
    async play() { this.paused = false; }, pause() { this.paused = true; },
  })) Object.defineProperty(media, key, { value, writable: true });
  media.volume = 0.25;
  media.muted = true;
</script>`;

try {
  const page = await browser.newPage({ locale: 'zh-CN' });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript({ content: '{const unsafeWindow = window;\n' + script + '\n}' });
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (url.pathname === '/maps/manifest.json') {
      // Exercise the lightweight map preview without fetching the multi-GB asset bundle.
      return route.fulfill({ json: { maps: [] }, headers: { 'access-control-allow-origin': '*' } });
    }
    if (url.hostname === 'cs-watch.zxilly.com') {
      const response = await route.fetch({ url: app + url.pathname });
      return route.fulfill({ response });
    }
    if (route.request().isNavigationRequest() && !route.request().frame().parentFrame()) {
      return route.fulfill({ contentType: 'text/html', body: player,
        headers: { 'content-security-policy': "require-trusted-types-for 'script'" } });
    }
    return route.abort();
  });
  const host = page.locator('#watch3d-panel-host');
  const frame = page.frameLocator('#watch3d-panel-host iframe');
  const signal = frame.locator('[data-page-signal]');
  const button = name => frame.getByRole('button', { name, exact: true });
  const navigate = path => page.evaluate(path => history.pushState({}, '', path), path);
  const seek = time => page.evaluate(time => { document.querySelector('#movie').currentTime = time; }, time);
  for (const [domain, path, time, match] of [
    ['www.bilibili.com', '/video/BV16WCUzAEZN/?p=1&t=77', 8, /M1 Dust2/],
    ['www.youtube.com', '/watch?v=46rF9XLm4N0', 19606, /M1 Dust2/],
    ['www.twitch.tv', '/videos/2939040599', 6398, /M1 Mirage/],
    ['live.bilibili.com', '/196', 600, /选择 CSTV/],
    ['www.douyu.com', '/6657', 820, /选择 CSTV/],
  ]) {
    await page.goto('https://' + domain + '/');
    assert.equal(await host.count(), 0);
    await seek(time);
    await navigate(path);
    await host.locator('#launch').click();
    await signal.getByText('已联动').waitFor();
    await signal.getByText(match).waitFor();
    assert.equal(await frame.locator('iframe').count(), 0);
    assert.deepEqual(await page.evaluate(() => {
      const video = document.querySelector('#movie');
      return [video.paused, video.volume, video.muted, video.currentTime, !!window.__CS_WATCH3D_BRIDGE__];
    }), [true, 0.25, true, time, false]);
    await button('播放').click();
    await page.waitForFunction(() => !document.querySelector('#movie').paused);
    await button('暂停').click();
    await page.waitForFunction(() => document.querySelector('#movie').paused);
    const media = await page.locator('#movie').elementHandle();
    const raised = page.locator('[data-watch3d-player]');
    const split = await raised.boundingBox();
    assert.ok(split.width > 400 && split.x > 500);
    await host.locator('#pip').click();
    await page.waitForFunction(width => document.querySelector('[data-watch3d-player]').clientWidth < width,
      split.width - 30);
    if (domain === 'www.bilibili.com') {
      await button('语言').click();
      await button('English').click();
      await host.locator('#split[aria-label="Side by side"]').waitFor();
      await frame.locator('.locale-switch').click();
      await button('简体中文').click();
      await host.locator('#split[aria-label="双屏"]').waitFor();
    }
    await host.locator('#fullscreen').click();
    await page.waitForFunction(() => !!document.fullscreenElement);
    assert.ok(await raised.isVisible());
    await host.locator('#fullscreen').click();
    await page.waitForFunction(() => !document.fullscreenElement);
    await host.locator('#float').click();
    assert.equal(await raised.count(), 0);
    await host.locator('#split').click();
    await raised.waitFor();
    assert.ok(await media.evaluate(node => node === document.querySelector('#movie')));
    assert.equal(await media.evaluate(node => node.currentTime), time);
    if (domain === 'www.bilibili.com') {
      const file = frame.getByLabel('选择 .dem');
      await file.setInputFiles({ name: '2400796-m4.dem', mimeType: 'application/octet-stream', buffer: Buffer.alloc(0) });
      await signal.getByText(/打开对应 P4/).waitFor();
      await button('取消').click();
      await navigate(path + '&spm_id_from=test');
      await navigate('/video/BV16WCUzAEZN/?p=3');
      await signal.getByText(/M3 Inferno/).waitFor();
      await button('打开信号源与地图设置').click();
      assert.equal(await frame.getByLabel('视频源').count(), 0);
      await button('关闭面板').click();
    }
    if (domain === 'www.youtube.com') {
      await seek(23400);
      await signal.getByText(/M2 Ancient/).waitFor();
      await seek(19650);
      await signal.getByText(/M1 Dust2/).waitFor();
    }
    await host.locator('#close').click();
    assert.equal(await raised.count(), 0);
    assert.equal(await page.locator('#movie_player').getAttribute('popover'), null);
    assert.equal(await host.locator('iframe').count(), 0);
    await navigate('/');
    await host.waitFor({ state: 'detached' });
    console.log('PASS', domain);
  }
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
  await server.close();
}
