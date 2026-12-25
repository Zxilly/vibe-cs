// Replay actual mip promotions on the final, frozen camera. Read pixels
// outside the frame/transfer measurements and keep water at the same time.
// A large off-screen texture should contribute nothing to this metric.
export async function centerDetail(promotions) {
  const { renderer, post, sandbox } = arena;
  const { resident } = sandbox.detail.stream;
  const canvas = renderer.domElement;
  const width = Math.floor(canvas.width * 0.4), height = Math.floor(canvas.height * 0.4);
  const crop = document.createElement('canvas');
  crop.width = width;
  crop.height = height;
  const ctx = crop.getContext('2d', { willReadFrequently: true });
  const render = post.render;
  const water = sandbox.effects.uWaterTime;
  const fixed = water.value;
  post.render = function () {
    water.value = fixed;
    render.call(this);
  };
  async function snapshot() {
    await new Promise(resolve => requestAnimationFrame(resolve));
    ctx.drawImage(canvas, (canvas.width - width) / 2, (canvas.height - height) / 2,
      width, height, 0, 0, width, height);
    return ctx.getImageData(0, 0, width, height).data;
  }
  const final = await snapshot();
  async function error() {
    const pixels = await snapshot();
    let total = 0;
    for (let i = 0; i < pixels.length; i++) total += Math.abs(final[i] - pixels[i]);
    return total / (width * height * 3);
  }
  const restore = new Map();
  for (const entry of resident.keys()) {
    const bindings = entry.bindings.map(({ surface, slot, base }) => ({ surface, slot, base, hd: surface[slot] }));
    restore.set(entry.view.texture, () => {
      for (const { surface, slot, hd } of bindings) surface[slot] = hd;
    });
    for (const { surface, slot, base } of bindings) surface[slot] = base;
  }
  try {
    const initial = await error();
    const curve = [];
    for (const { ms, id } of promotions) {
      restore.get(id)?.();
      curve.push({ ms, id, error: await error() });
    }
    // Require the threshold to hold for the rest of the shot.
    const time = fraction => curve[curve.findLastIndex(v => v.error > initial * (1 - fraction)) + 1]?.ms;
    return { width, height, initial, halfMs: time(0.5), clearMs: time(0.9), curve };
  } finally {
    for (const reset of restore.values()) reset();
    post.render = render;
  }
}
