// Local Vite instrumentation shared by the browser checks. Nothing ships in the app.
export async function instrumentNuke(page, quality) {
  async function append(path, code) {
    await page.route('**/src/' + path + '.ts*', async route => {
      const response = await route.fetch();
      await route.fulfill({ response, body: await response.text() + '\n' + code });
    });
  }
  await append('store/useWatchStore', `
    window.store = useWatchStore;
    store.getState().setSelectedMapId('de_nuke');
    store.getState().setRenderQuality(${JSON.stringify(quality)});
  `);
  await append('renderer/ArenaScene', `
    const setMap = ArenaScene.prototype.setMap;
    ArenaScene.prototype.setMap = function (...args) {
      window.arena = this;
      return setMap.apply(this, args);
    };
  `);
}

// Executed in the browser by Playwright.
export function approachB() {
  const { rig, sandbox } = arena;
  rig.setCameraPreset('free');
  const target = sandbox.mapTransform.source2ToSandbox({ x: 720, y: -975, z: -735 });
  rig.controls.target.copy(target);
  rig.goal.position.setFromSphericalCoords(sandbox.mapTransform.scale * 370, 0.6, 0.32).add(target);
  rig.controls.update();
}
