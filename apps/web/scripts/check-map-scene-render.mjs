#!/usr/bin/env node
/**
 * Draws map scenes with the production Scene3DRenderer in a real WebGL context
 * (headless Edge or Chrome) and fails on any shader or program error. jsdom
 * cannot compile GLSL, so this is the only check that the shader text links.
 *
 * Usage:
 *   node scripts/check-map-scene-render.mjs [--scene name=path.vmsc ...] [--out dir] [--frames n]
 *     [--views views.json] [--compare baseline-dir] [--gpu hardware|swiftshader] [--gpu-bytes] [--headed]
 *
 * The synthetic mock scene is always drawn. Each --scene adds a baked artifact
 * (for example one written by the real-install `builds_the_scenes_of_installed_maps`
 * test). With --out, a PNG per view, stats.json and views.json are written there.
 * Pass an earlier views.json with --views so the same camera poses are drawn, and
 * an earlier --out directory with --compare to print metric deltas.
 *
 * With --gpu-bytes, `gpuBytes` is what one renderer's context asked the driver
 * for by its first frame (buffers, textures by mip level, renderbuffers by
 * sample), split into the map's resources and its render targets. The canvas's
 * own (antialiased) buffers are not GL calls: `gpuBytes.drawingBuffer` gives their size
 * and sample count. The tracking wraps GL calls until that first frame, so
 * `firstFrameMs` of such a run is not comparable with one without it.
 */
import { createReadStream } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { createServer } from 'vite';

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function parseArguments(argv) {
  /** @type {{ scenes: { name: string, path: string }[], out: string | null, frames: number, headed: boolean, gpu: string, gpuBytes: boolean, views: string | null, compare: string | null }} */
  const options = { scenes: [], out: null, frames: 30, headed: false, gpu: 'hardware', gpuBytes: false, views: null, compare: null };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === '--scene') {
      const value = argv[++index] ?? '';
      const split = value.indexOf('=');
      if (split <= 0) throw new Error(`--scene expects name=path, got "${value}"`);
      options.scenes.push({ name: value.slice(0, split), path: resolve(value.slice(split + 1)) });
    } else if (argument === '--out') options.out = resolve(argv[++index] ?? '');
    else if (argument === '--frames') options.frames = Number(argv[++index]);
    else if (argument === '--views') options.views = resolve(argv[++index] ?? '');
    else if (argument === '--compare') options.compare = resolve(argv[++index] ?? '');
    else if (argument === '--headed') options.headed = true;
    else if (argument === '--gpu-bytes') options.gpuBytes = true;
    else if (argument === '--gpu') options.gpu = argv[++index] === 'swiftshader' ? 'swiftshader' : 'hardware';
    else throw new Error(`unknown argument ${argument}`);
  }
  return options;
}

const options = parseArguments(process.argv.slice(2));

const harnessPath = '/__map-scene-render-check.html';
const harnessHtml = '<!doctype html><html><head><style>html,body{margin:0;height:100%;background:#000}canvas{display:block;width:1280px;height:720px}</style></head><body></body></html>';
/** Serves the harness page and the scene files; large bodies must not go through Playwright routing. */
const harnessPlugin = {
  name: 'map-scene-render-check',
  configureServer(viteServer) {
    viteServer.middlewares.use((request, response, next) => {
      const path = decodeURIComponent((request.url ?? '').split('?')[0]);
      if (path === '/favicon.ico') {
        response.statusCode = 204;
        response.end();
        return;
      }
      if (path === harnessPath) {
        response.setHeader('content-type', 'text/html');
        response.end(harnessHtml);
        return;
      }
      const scene = options.scenes.find((candidate) => path === `/__scene/${candidate.name}`);
      if (scene === undefined) { next(); return; }
      response.setHeader('content-type', 'application/octet-stream');
      createReadStream(scene.path).pipe(response);
    });
  },
};
const server = await createServer({ root: webRoot, logLevel: 'error', plugins: [harnessPlugin], server: { port: 0, strictPort: false } });
await server.listen();
const origin = server.resolvedUrls.local[0].replace(/\/$/, '');

async function launch() {
  // The desktop shell also ignores the GPU blocklist (see apps/desktop/src-tauri/src/lib.rs).
  const args = options.gpu === 'swiftshader'
    ? ['--enable-unsafe-swiftshader', '--use-angle=swiftshader']
    : ['--ignore-gpu-blocklist'];
  for (const channel of ['msedge', 'chrome']) {
    try {
      return await chromium.launch({ channel, headless: !options.headed, args });
    } catch {
      // Try the next installed browser.
    }
  }
  throw new Error('No Edge or Chrome installation found for playwright-core.');
}

const browser = await launch();
const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
const problems = [];
page.on('console', (message) => {
  const text = message.text();
  if (message.type() === 'error' || /THREE\.WebGL(Program|Renderer)|Shader Error|GL_INVALID|WebGL: /i.test(text)) problems.push(`[console.${message.type()}] ${text}`);
});
page.on('pageerror', (error) => problems.push(`[pageerror] ${error.stack ?? error.message}`));

await page.goto(`${origin}${harnessPath}`);

const scenes = [{ name: 'mock', url: null }, ...options.scenes.map((scene) => ({ name: scene.name, url: `/__scene/${encodeURIComponent(scene.name)}` }))];
const { gpu, capabilities } = await page.evaluate(() => {
  const gl = document.createElement('canvas').getContext('webgl2');
  if (gl === null) return { gpu: 'no WebGL2', capabilities: {} };
  const debug = gl.getExtension('WEBGL_debug_renderer_info');
  return {
    gpu: String(gl.getParameter(debug ? debug.UNMASKED_RENDERER_WEBGL : gl.RENDERER)),
    capabilities: {
      colorBufferHalfFloat: gl.getExtension('EXT_color_buffer_half_float') !== null || gl.getExtension('EXT_color_buffer_float') !== null,
      colorBufferFloat: gl.getExtension('EXT_color_buffer_float') !== null,
      maxSamples: gl.getParameter(gl.MAX_SAMPLES),
      s3tc: gl.getExtension('WEBGL_compressed_texture_s3tc') !== null,
      bptc: gl.getExtension('EXT_texture_compression_bptc') !== null,
      rgtc: gl.getExtension('EXT_texture_compression_rgtc') !== null,
    },
  };
});
console.log(`GPU: ${gpu} ${JSON.stringify(capabilities)}`);
const report = { browser: browser.version(), gpu, capabilities, scenes: [] };
const chosenViews = {};
const givenViews = options.views === null ? {} : JSON.parse(await readFile(options.views, 'utf8'));
let failed = false;

for (const scene of scenes) {
  const before = problems.length;
  const result = await page.evaluate(async ({ url, frames, views: givenViews, trackBytes }) => {
    let fixedViews = givenViews;
    const [{ Scene3DRenderer }, { decodeMapScene }, { mockMapScene }] = await Promise.all([
      import('/src/domain/scene3d/Scene3DRenderer.ts'),
      import('/src/data/mapSceneBinary.ts'),
      import('/src/dev/mockMapScene.ts'),
    ]);
    const nextFrame = () => new Promise((done) => requestAnimationFrame(() => done()));
    // Disposing forces a context loss, so every scene gets a fresh canvas.
    document.querySelector('canvas')?.remove();
    const canvas = document.body.appendChild(document.createElement('canvas'));
    const fetchStarted = performance.now();
    const bytes = url === null ? mockMapScene() : await (await fetch(url)).arrayBuffer();
    const decodeStarted = performance.now();
    const map = decodeMapScene(bytes);
    const decodeMs = performance.now() - decodeStarted;
    // Allocation sizes, tracked on the renderer's context until its first frame (--gpu-bytes).
    const BYTES = {
      0x8058: 4, 0x8C43: 4, 0x8051: 3, 0x8C41: 3, 0x881A: 8, 0x881B: 6, 0x8814: 16, 0x8815: 12, 0x8229: 1, 0x822B: 2,
      0x822D: 2, 0x822F: 4, 0x822E: 4, 0x8230: 8, 0x8059: 4, 0x8C3A: 4, 0x8C3D: 4, 0x81A5: 2, 0x81A6: 4, 0x8CAC: 4,
      0x88F0: 4, 0x8CAD: 8, 0x1908: 4, 0x1907: 3, 0x1903: 1, 0x8227: 2,
    };
    const BLOCK = {
      0x83F0: 8, 0x83F1: 8, 0x8C4C: 8, 0x8C4D: 8, 0x83F2: 16, 0x83F3: 16, 0x8C4E: 16, 0x8C4F: 16,
      0x8E8C: 16, 0x8E8D: 16, 0x8E8E: 16, 0x8E8F: 16, 0x8DBB: 8, 0x8DBC: 8, 0x8DBD: 16, 0x8DBE: 16,
    };
    const unknownFormats = new Set();
    const levelBytes = (format, type, width, height, depth) => {
      if (BLOCK[format] !== undefined) return Math.ceil(width / 4) * Math.ceil(height / 4) * depth * BLOCK[format];
      // Unsized formats take their size from the type: half or full floats.
      const texel = (format === 0x1908 || format === 0x1907) && (type === 0x140B || type === 0x8D61) ? BYTES[format] * 2
        : (format === 0x1908 || format === 0x1907) && type === 0x1406 ? BYTES[format] * 4 : BYTES[format];
      if (texel === undefined) unknownFormats.add(format.toString(16));
      return width * height * depth * (texel ?? 4);
    };
    const tracked = { buffers: new Map(), textures: new Map(), renderbuffers: new Map(), targets: new Set() };
    const wrapped = [];
    let glContext = null;
    const getContext = canvas.getContext.bind(canvas);
    if (trackBytes) canvas.getContext = (kind, attributes) => {
      const gl = getContext(kind, attributes);
      if (gl === null || glContext !== null) return gl;
      glContext = gl;
      const units = new Map();
      let unit = 0;
      const buffers = new Map();
      let renderbuffer = null;
      const wrap = (name, after) => {
        const call = gl[name].bind(gl);
        wrapped.push(name);
        gl[name] = (...args) => { const result = call(...args); after(result, ...args); return result; };
      };
      const boundTexture = (target) => {
        const face = target >= 0x8515 && target <= 0x851A;
        return units.get(unit)?.get(face ? 0x8513 : target);
      };
      const setLevel = (texture, key, bytes) => {
        if (texture === undefined || texture === null) return;
        if (!tracked.textures.has(texture)) tracked.textures.set(texture, new Map());
        tracked.textures.get(texture).set(key, bytes);
      };
      wrap('activeTexture', (_, value) => { unit = value; });
      wrap('bindTexture', (_, target, texture) => {
        if (!units.has(unit)) units.set(unit, new Map());
        units.get(unit).set(target, texture);
      });
      wrap('texStorage2D', (_, target, levels, format, width, height) => {
        let bytes = 0;
        for (let level = 0; level < levels; level += 1) bytes += levelBytes(format, 0, Math.max(1, width >> level), Math.max(1, height >> level), 1);
        setLevel(boundTexture(target), 'storage', bytes * (target === 0x8513 ? 6 : 1));
      });
      wrap('texStorage3D', (_, target, levels, format, width, height, depth) => {
        let bytes = 0;
        for (let level = 0; level < levels; level += 1) {
          bytes += levelBytes(format, 0, Math.max(1, width >> level), Math.max(1, height >> level), target === 0x806F ? Math.max(1, depth >> level) : depth);
        }
        setLevel(boundTexture(target), 'storage', bytes);
      });
      wrap('texImage2D', (_, target, level, format, ...rest) => {
        const [width, height, type] = rest.length >= 6 ? [rest[0], rest[1], rest[4]] : [rest[2].width, rest[2].height, rest[1]];
        setLevel(boundTexture(target), `${target}:${level}`, levelBytes(format, type, width, height, 1));
      });
      wrap('texImage3D', (_, target, level, format, width, height, depth, _border, _format, type) => {
        setLevel(boundTexture(target), `${target}:${level}`, levelBytes(format, type, width, height, depth));
      });
      wrap('compressedTexImage2D', (_, target, level, format, width, height) => {
        setLevel(boundTexture(target), `${target}:${level}`, levelBytes(format, 0, width, height, 1));
      });
      wrap('generateMipmap', (_, target) => {
        const levels = tracked.textures.get(boundTexture(target));
        const base = levels?.get(`${target}:0`);
        if (base !== undefined) levels.set('mips', base / 3);
      });
      wrap('deleteTexture', (_, texture) => { tracked.textures.delete(texture); });
      wrap('bindBuffer', (_, target, buffer) => { buffers.set(target, buffer); });
      wrap('bufferData', (_, target, data, _usage, offset = 0, length = 0) => {
        const buffer = buffers.get(target);
        if (buffer === null || buffer === undefined) return;
        tracked.buffers.set(buffer, typeof data === 'number' ? data
          : length > 0 ? length * (data.BYTES_PER_ELEMENT ?? 1) : data.byteLength - offset * (data.BYTES_PER_ELEMENT ?? 1));
      });
      wrap('deleteBuffer', (_, buffer) => { tracked.buffers.delete(buffer); });
      wrap('bindRenderbuffer', (_, _target, value) => { renderbuffer = value; });
      wrap('renderbufferStorage', (_, _target, format, width, height) => {
        tracked.renderbuffers.set(renderbuffer, levelBytes(format, 0, width, height, 1));
      });
      wrap('renderbufferStorageMultisample', (_, _target, samples, format, width, height) => {
        tracked.renderbuffers.set(renderbuffer, Math.max(1, samples) * levelBytes(format, 0, width, height, 1));
      });
      wrap('deleteRenderbuffer', (_, value) => { tracked.renderbuffers.delete(value); });
      wrap('framebufferTexture2D', (_, _target, _attachment, _textarget, texture) => { if (texture !== null) tracked.targets.add(texture); });
      wrap('framebufferTextureLayer', (_, _target, _attachment, texture) => { if (texture !== null) tracked.targets.add(texture); });
      return gl;
    };
    let presented = 0;
    const view = new Scene3DRenderer(canvas, () => {}, () => { throw new Error('WebGL context lost'); }, () => { presented += 1; });
    view.setState({
      frames: [], tick: 0, readTick: null, tickRate: 64, selectedPlayerId: null, mode: 'free',
      cameraSamples: null, cameraAspectRatio: null, cameraDiagnostics: null,
      showPlayers: false, showUtilities: false, showBomb: false, cutaway: false,
    });
    await nextFrame();
    const uploadStarted = performance.now();
    const drawable = view.setMap(map);
    // oxlint-disable-next-line eslint/no-unmodified-loop-condition -- the renderer's present callback increments it
    while (presented === 0) await nextFrame();
    const firstFrameMs = performance.now() - uploadStarted;
    // Timing must not pay for the tracking.
    for (const name of wrapped) delete glContext[name];
    const textureBytes = (target) => [...tracked.textures].filter(([texture]) => tracked.targets.has(texture) === target)
      .reduce((sum, [, levels]) => sum + [...levels.values()].reduce((a, b) => a + b, 0), 0);
    const renderbufferBytes = [...tracked.renderbuffers.values()].reduce((a, b) => a + b, 0);
    const gpuBytes = trackBytes ? {
      mapBuffers: [...tracked.buffers.values()].reduce((a, b) => a + b, 0),
      mapTextures: textureBytes(false),
      targets: textureBytes(true) + renderbufferBytes,
      unknownFormats: [...unknownFormats],
      drawingBuffer: [glContext.drawingBufferWidth, glContext.drawingBufferHeight, glContext.getParameter(glContext.SAMPLES)],
    } : undefined;
    // Private members are reached on purpose: this is a diagnostic harness.
    const internals = view;
    const gl = internals.renderer.getContext();
    const pixel = new Uint8Array(4);
    const views = [];
    const timeFrames = async (label) => {
      const times = [];
      for (let index = 0; index < frames; index += 1) {
        internals.dirty = true;
        const before = presented;
        // oxlint-disable-next-line eslint/no-unmodified-loop-condition -- the renderer's present callback increments it
        while (presented === before) await nextFrame();
        const started = performance.now();
        internals.dirty = true;
        internals.draw();
        gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
        times.push(performance.now() - started);
        cancelAnimationFrame(internals.raf);
        internals.raf = requestAnimationFrame(internals.draw);
      }
      times.sort((a, b) => a - b);
      const info = internals.renderer.info;
      views.push({
        label,
        drawCalls: info.render.calls,
        triangles: info.render.triangles,
        medianFrameMs: Number(times[Math.floor(times.length / 2)].toFixed(2)),
        image: canvas.toDataURL('image/png'),
      });
    };
    const root = internals.map?.root;
    const bounds = internals.map?.bounds;
    const pose = (view) => {
      internals.camera.position.fromArray(view.position);
      internals.controls.target.fromArray(view.target);
      internals.controls.update();
    };
    if (fixedViews === null) {
      fixedViews = [];
      internals.resetView();
      internals.controls.update();
      fixedViews.push({ label: 'overview', position: internals.camera.position.toArray(), target: internals.controls.target.toArray() });
      if (root !== undefined && bounds !== undefined) {
        // Eye-height views: floor points on a grid over the map's middle, each looking
        // along its longest open sight line; the three most open are kept.
        const size = bounds.getSize(internals.position.clone());
        const down = internals.direction.clone().set(0, -1, 0);
        const candidates = [];
        for (let gx = 0; gx < 4; gx += 1) for (let gz = 0; gz < 4; gz += 1) {
          const x = bounds.min.x + size.x * (0.2 + 0.2 * gx);
          const z = bounds.min.z + size.z * (0.2 + 0.2 * gz);
          internals.ray.far = Infinity;
          internals.ray.set(internals.position.clone().set(x, bounds.max.y + 1, z), down);
          const floor = internals.ray.intersectObject(root, true)[0]?.point;
          if (floor === undefined) continue;
          const eye = floor.clone().setY(floor.y + 64);
          let best = { distance: 0, direction: null };
          for (let turn = 0; turn < 8; turn += 1) {
            const angle = (turn / 8) * Math.PI * 2;
            const direction = down.clone().set(Math.cos(angle), 0, Math.sin(angle));
            internals.ray.set(eye, direction);
            internals.ray.far = 6000;
            const hit = internals.ray.intersectObject(root, true)[0];
            const distance = hit?.distance ?? 6000;
            if (distance > best.distance) best = { distance, direction };
          }
          if (best.direction !== null) candidates.push({ eye, ...best });
        }
        candidates.sort((a, b) => b.distance - a.distance);
        candidates.slice(0, 3).forEach((candidate, index) => fixedViews.push({
          label: `street${index + 1}`,
          position: candidate.eye.toArray(),
          target: candidate.eye.clone().addScaledVector(candidate.direction, 400).setY(candidate.eye.y - 16).toArray(),
        }));
        internals.ray.far = Infinity;
      }
    }
    for (const view of fixedViews) {
      pose(view);
      await timeFrames(view.label);
    }
    // The opaque sort numbers the surfaces' shader variants (mapSceneMaterials surfaceProgram) as Three links
    // them: among the surfaces it sorts, each number must name one linked program, and each program one number.
    // A blended surface is not in that sort, and a two-sided one is drawn as a back and a front pass.
    const linkedBy = new Map();
    const numberedBy = new Map();
    for (const scene of [root, internals.map?.background?.scene]) scene?.traverse((object) => {
      const number = object.material?.userData.program;
      if (number === undefined || object.material.transparent) return;
      const program = internals.renderer.properties.get(object.material).currentProgram;
      if (!linkedBy.has(number)) linkedBy.set(number, new Set());
      if (!numberedBy.has(program)) numberedBy.set(program, new Set());
      linkedBy.get(number).add(program);
      numberedBy.get(program).add(number);
    });
    // Three's program key is its parameters joined by commas: name the ones that differ.
    const keyDifference = (programs) => {
      const [first, ...others] = [...programs].map((program) => program.cacheKey.split(','));
      const differing = first.flatMap((part, index) => others.some((key) => key[index] !== part) ? [index] : []);
      return differing.map((index) => `#${index} ${[first, ...others].map((key) => key[index]).join(' / ')}`).join('; ');
    };
    const programProblems = [
      ...[...linkedBy].filter(([, linked]) => linked.size > 1)
        .map(([number, linked]) => `surface program ${number} links ${linked.size} programs (key ${keyDifference(linked)})`),
      ...[...numberedBy].filter(([, numbers]) => numbers.size > 1).map(([, numbers]) => `one program numbered ${[...numbers].join(', ')}`),
    ];
    const info = internals.renderer.info;
    const programs = (info.programs ?? []).map((program) => program.name ?? program.cacheKey?.slice(0, 40));
    const stats = {
      drawable,
      bytes: bytes.byteLength,
      fetchMs: Number((decodeStarted - fetchStarted).toFixed(1)),
      decodeMs: Number(decodeMs.toFixed(1)),
      firstFrameMs: Number(firstFrameMs.toFixed(1)),
      checkShaderErrors: internals.renderer.debug.checkShaderErrors,
      gpuBytes,
      programs: programs.length,
      opaqueSurfacePrograms: linkedBy.size,
      geometries: info.memory.geometries,
      textures: info.memory.textures,
      views,
      fixedViews,
      programProblems,
    };
    view.dispose();
    return stats;
  }, { url: scene.url, frames: options.frames, views: givenViews[scene.name] ?? null, trackBytes: options.gpuBytes });
  const sceneProblems = [...problems.slice(before), ...result.programProblems];
  if (!result.drawable) sceneProblems.push('setMap reported the scene as not drawable on this GPU');
  if (sceneProblems.length > 0) failed = true;
  const { views, fixedViews, programProblems: _programProblems, ...summary } = result;
  chosenViews[scene.name] = fixedViews;
  console.log(`${scene.name}: ${JSON.stringify(summary)}`);
  for (const view of views) console.log(`  ${view.label}: ${view.drawCalls} draw calls, ${view.triangles} triangles, median ${view.medianFrameMs} ms/frame`);
  for (const problem of sceneProblems) console.error(`  PROBLEM ${problem}`);
  if (options.out !== null) {
    await mkdir(options.out, { recursive: true });
    for (const view of views) await writeFile(join(options.out, `${scene.name}-${view.label}.png`), Buffer.from(view.image.split(',')[1], 'base64'));
  }
  report.scenes.push({ name: scene.name, ...summary, views: views.map(({ image: _image, ...view }) => view), problems: sceneProblems });
}

if (options.out !== null) {
  await writeFile(join(options.out, 'stats.json'), `${JSON.stringify(report, null, 2)}\n`);
  await writeFile(join(options.out, 'views.json'), `${JSON.stringify(chosenViews, null, 2)}\n`);
}
if (options.compare !== null) {
  const baseline = JSON.parse(await readFile(join(options.compare, 'stats.json'), 'utf8'));
  console.log(`Compared with ${options.compare}:`);
  for (const scene of report.scenes) {
    const old = baseline.scenes.find((candidate) => candidate.name === scene.name);
    if (old === undefined) continue;
    const delta = (key) => `${key} ${String(old[key])} -> ${String(scene[key])}`;
    console.log(`  ${scene.name}: ${['bytes', 'decodeMs', 'firstFrameMs', 'programs', 'geometries', 'textures'].map(delta).join(', ')}`);
    for (const view of scene.views) {
      const before = old.views.find((candidate) => candidate.label === view.label);
      if (before !== undefined) console.log(`    ${view.label}: draw calls ${before.drawCalls} -> ${view.drawCalls}, triangles ${before.triangles} -> ${view.triangles}, ms ${before.medianFrameMs} -> ${view.medianFrameMs}`);
    }
  }
}
await browser.close();
await server.close();
if (failed) {
  console.error('Map scene render check FAILED.');
  process.exit(1);
}
console.log(`Map scene render check passed (${report.browser}).`);
