#!/usr/bin/env node
/**
 * Draws map scenes with the production Scene3DRenderer in a real WebGL context
 * (headless Edge or Chrome) and fails on any shader compile or link error. jsdom
 * cannot compile GLSL, so this is the only check that the shader text links.
 *
 * Usage:
 *   node scripts/check-map-scene-render.mjs [--scene name=path.vmsc[,probes.vlpv] ...] [--probes name=probes.vlpv ...]
 *     [--out dir] [--frames n] [--views views.json] [--compare baseline-dir] [--gpu hardware|swiftshader] [--headed]
 *
 * The synthetic mock scene (src/dev/mockMapScene.ts, without light probes) is always drawn. Each --scene adds a
 * baked .vmsc artifact; its light probes (.vlpv) come after a comma or from a --probes with the same name, and
 * reach the renderer through setLightProbes once the map is set, as Scene3DView gives them.
 *
 * Each map is drawn from several camera poses: the renderer's own overview, three eye-height street views, and,
 * when the map has them, views above, at and below a water surface and near and inside foliage, so that most of
 * the map's shader variants are linked and drawn. Every program the renderer linked is then checked for its
 * link status, drawn or not.
 *
 * With --out, a PNG per view, stats.json and views.json are written there. Pass an earlier views.json with
 * --views so the same camera poses are drawn, and an earlier --out directory with --compare to print deltas.
 */
import { createReadStream } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { createServer } from 'vite';

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/** `name=value`, split at the first `=`. */
function namedValue(flag, value) {
  const split = value.indexOf('=');
  if (split <= 0) throw new Error(`${flag} expects name=path, got "${value}"`);
  return [value.slice(0, split), value.slice(split + 1)];
}

function parseArguments(argv) {
  /** @type {{ scenes: { name: string, path: string, probes: string | null }[], out: string | null, frames: number, headed: boolean, gpu: string, views: string | null, compare: string | null }} */
  const options = { scenes: [], out: null, frames: 30, headed: false, gpu: 'hardware', views: null, compare: null };
  const probes = [];
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === '--scene') {
      const [name, paths] = namedValue(argument, argv[++index] ?? '');
      const [scene, probe] = paths.split(',');
      if (name === 'mock' || options.scenes.some((candidate) => candidate.name === name)) throw new Error(`scene name "${name}" is taken`);
      options.scenes.push({ name, path: resolve(scene), probes: probe === undefined || probe === '' ? null : resolve(probe) });
    } else if (argument === '--probes') probes.push(namedValue(argument, argv[++index] ?? ''));
    else if (argument === '--out') options.out = resolve(argv[++index] ?? '');
    else if (argument === '--frames') options.frames = Math.max(1, Number(argv[++index]));
    else if (argument === '--views') options.views = resolve(argv[++index] ?? '');
    else if (argument === '--compare') options.compare = resolve(argv[++index] ?? '');
    else if (argument === '--headed') options.headed = true;
    else if (argument === '--gpu') options.gpu = argv[++index] === 'swiftshader' ? 'swiftshader' : 'hardware';
    else throw new Error(`unknown argument ${argument}`);
  }
  for (const [name, path] of probes) {
    const scene = options.scenes.find((candidate) => candidate.name === name);
    if (scene === undefined) throw new Error(`--probes names no --scene "${name}"`);
    scene.probes = resolve(path);
  }
  if (!Number.isFinite(options.frames)) throw new Error('--frames expects a number');
  return options;
}

const options = parseArguments(process.argv.slice(2));

const harnessPath = '/__map-scene-render-check.html';
const harnessHtml = '<!doctype html><html><head><style>html,body{margin:0;height:100%;background:#000}canvas{display:block;width:1280px;height:720px}</style></head><body></body></html>';
/** Serves the harness page and the artifacts; large bodies must not go through Playwright routing. */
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
        // Vite's HTML transform adds the React refresh preamble that the renderer's .tsx imports expect.
        viteServer.transformIndexHtml(path, harnessHtml).then((html) => {
          response.setHeader('content-type', 'text/html');
          response.end(html);
        }, next);
        return;
      }
      const match = /^\/__(scene|probes)\/(.+)$/.exec(path);
      const scene = match === null ? undefined : options.scenes.find((candidate) => candidate.name === match[2]);
      const file = scene === undefined ? null : match[1] === 'scene' ? scene.path : scene.probes;
      if (file === null) { next(); return; }
      response.setHeader('content-type', 'application/octet-stream');
      createReadStream(file).pipe(response);
    });
  },
};
const server = await createServer({ root: webRoot, logLevel: 'error', plugins: [harnessPlugin], server: { port: 0, strictPort: false } });
await server.listen();
const origin = server.resolvedUrls.local[0].replace(/\/$/, '');

async function launch() {
  // The desktop shell also ignores the GPU blocklist.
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

const scenes = [
  { name: 'mock', url: null, probesUrl: null },
  ...options.scenes.map((scene) => ({
    name: scene.name,
    url: `/__scene/${encodeURIComponent(scene.name)}`,
    probesUrl: scene.probes === null ? null : `/__probes/${encodeURIComponent(scene.name)}`,
  })),
];
const { gpu, capabilities } = await page.evaluate(() => {
  const gl = document.createElement('canvas').getContext('webgl2');
  if (gl === null) return { gpu: 'no WebGL2', capabilities: {} };
  const debug = gl.getExtension('WEBGL_debug_renderer_info');
  return {
    gpu: String(gl.getParameter(debug ? debug.UNMASKED_RENDERER_WEBGL : gl.RENDERER)),
    capabilities: {
      colorBufferFloat: gl.getExtension('EXT_color_buffer_float') !== null,
      parallelShaderCompile: gl.getExtension('KHR_parallel_shader_compile') !== null,
      maxSamples: gl.getParameter(gl.MAX_SAMPLES),
      s3tc: gl.getExtension('WEBGL_compressed_texture_s3tc') !== null,
      s3tcSrgb: gl.getExtension('WEBGL_compressed_texture_s3tc_srgb') !== null,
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
  const result = await page.evaluate(async ({ url, probesUrl, frames, views: givenViews }) => {
    const [{ Scene3DRenderer }, { decodeMapLightProbes, decodeMapScene }, { mockMapScene }, { sourcePoint }, { surfaceProgram }] = await Promise.all([
      import('/src/domain/scene3d/Scene3DRenderer.ts'),
      import('/src/data/mapSceneBinary.ts'),
      import('/src/dev/mockMapScene.ts'),
      import('/src/domain/scene3d/sceneMath.ts'),
      import('/src/domain/scene3d/mapSceneObjects.ts'),
    ]);
    const harnessProblems = [];
    const nextFrame = () => new Promise((done) => requestAnimationFrame(() => done()));
    /** Waits on a condition the renderer changes between frames; false when it timed out. */
    const until = async (condition, seconds) => {
      const deadline = performance.now() + seconds * 1000;
      while (!condition()) {
        if (performance.now() > deadline) return false;
        await nextFrame();
      }
      return true;
    };
    // Disposing forces a context loss, so every scene gets a fresh canvas.
    document.querySelector('canvas')?.remove();
    const canvas = document.body.appendChild(document.createElement('canvas'));
    const fetchStarted = performance.now();
    const bytes = url === null ? mockMapScene() : await (await fetch(url)).arrayBuffer();
    const probeBytes = probesUrl === null ? null : await (await fetch(probesUrl)).arrayBuffer();
    const decodeStarted = performance.now();
    const map = decodeMapScene(bytes);
    const probes = probeBytes === null ? null : decodeMapLightProbes(probeBytes);
    const decodeMs = performance.now() - decodeStarted;
    let presented = 0;
    let lost = false;
    const view = new Scene3DRenderer(canvas, () => {}, () => { lost = true; }, () => { presented += 1; });
    await view.init();
    view.setState({
      frames: [], bulletTraces: [], heDetonations: [], tick: 0, readTick: null, tickRate: 64, selectedPlayerId: null, mode: 'free',
      cameraSamples: null, cameraAspectRatio: null, cameraDiagnostics: null,
      showPlayers: false, showUtilities: false, showBomb: false, cutaway: false,
    });
    await nextFrame();
    // Private members are reached on purpose: this is a diagnostic harness.
    const internals = view;
    const renderer = internals.pipeline.renderer;
    const gl = renderer.getContext();
    const stageStarted = performance.now();
    // Nothing is presented while the map stages, and its first frame can come in the same animation frame as the end of staging.
    const presentedBefore = presented;
    const drawable = view.setMap(map);
    view.setLightProbes(probes);
    // The renderer links the map's programs (compileAsync) before it attaches the map; until then it draws nothing new.
    const staged = drawable && await until(() => internals.worldStage.staging === null || lost, 600);
    if (drawable && !staged) harnessProblems.push('the map\'s programs did not finish linking within 600 s');
    const linkMs = performance.now() - stageStarted;
    if (staged && !await until(() => presented > presentedBefore || lost, 60)) {
      const { width, height, visible, isDirty } = internals.host;
      harnessProblems.push(`no frame was presented after the map was staged ${JSON.stringify({ width, height, visible, presentationHeld: internals.presentationHeld, dirty: isDirty, stopped: internals.stopped, framed: internals.cameraRig.isFramed, hidden: document.hidden })}`);
    }
    const firstFrameMs = performance.now() - stageStarted;
    const objects = internals.worldStage.map;
    if (drawable && objects?.root.parent == null) harnessProblems.push('the map was not attached to the scene');

    renderer.info.autoReset = false;
    const pixel = new Uint8Array(4);
    const views = [];
    const timeFrames = async (label) => {
      const times = [];
      let calls = 0;
      let triangles = 0;
      let image = '';
      internals.host.markDirty();
      const shown = presented;
      await until(() => presented > shown || lost, 30);
      for (let index = 0; index < frames; index += 1) {
        // The context-lost callback sets it between frames.
        if (lost) break;
        internals.host.stop();
        internals.host.markDirty();
        renderer.info.reset();
        const started = performance.now();
        internals.stepFrame(1 / 60);
        gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
        times.push(performance.now() - started);
        calls = renderer.info.render.calls;
        triangles = renderer.info.render.triangles;
        // The drawing buffer is only intact until this task ends.
        if (index === frames - 1) image = canvas.toDataURL('image/png');
        if (index < frames - 1) await nextFrame();
      }
      internals.host.start();
      times.sort((a, b) => a - b);
      views.push({
        label,
        drawCalls: calls,
        triangles,
        medianFrameMs: times.length === 0 ? null : Number(times[Math.floor(times.length / 2)].toFixed(2)),
        image,
      });
    };
    const pose = (fixed) => {
      void internals.cameraRig.controls.setLookAt(...fixed.position, ...fixed.target, false);
      internals.cameraRig.controls.update(0);
    };
    const root = objects?.root;
    const bounds = objects?.bounds;
    /** The largest section of the batches a material test picks, in Source units, with its material. */
    const largestSection = (test) => {
      let best = null;
      for (const batch of map.batches) {
        const material = map.materials[batch.material];
        if (material === undefined || !test(material)) continue;
        // A batch without sections is one range over all of its positions.
        const ranges = batch.sections.length > 0 ? batch.sections : [batch.positions.reduce((range, q, index) => {
          range.min[index % 3] = Math.min(range.min[index % 3], q);
          range.max[index % 3] = Math.max(range.max[index % 3], q);
          return range;
        }, { min: [Infinity, Infinity, Infinity], max: [-Infinity, -Infinity, -Infinity] })];
        for (const section of ranges) {
          if (!Number.isFinite(section.min[0])) continue;
          const min = section.min.map((q, axis) => map.origin[axis] + q * map.step[axis]);
          const max = section.max.map((q, axis) => map.origin[axis] + q * map.step[axis]);
          const area = (max[0] - min[0]) * (max[1] - min[1]);
          if (best === null || area > best.area) best = { min, max, area, material: batch.material };
        }
      }
      return best;
    };
    /** A pose in Source coordinates (Z up), converted for the renderer. */
    const sourcePose = (label, position, target) => ({ label, position: sourcePoint(position), target: sourcePoint(target) });
    let fixedViews = givenViews;
    if (fixedViews === null) {
      fixedViews = [];
      internals.cameraRig.resetView(undefined, null, bounds ?? null, false);
      fixedViews.push({
        label: 'overview',
        position: internals.cameraRig.camera.position.toArray(),
        target: internals.cameraRig.controls.getTarget(internals.cameraRig.position.clone()).toArray(),
      });
      if (root !== undefined && bounds !== undefined) {
        // Eye-height views: floor points on a grid over the map's middle, each looking
        // along its longest open sight line; the three most open are kept.
        const size = bounds.getSize(internals.cameraRig.position.clone());
        const down = internals.cameraRig.direction.clone().set(0, -1, 0);
        const ray = internals.actorStage.raycaster;
        const candidates = [];
        for (let gx = 0; gx < 4; gx += 1) for (let gz = 0; gz < 4; gz += 1) {
          const x = bounds.min.x + size.x * (0.2 + 0.2 * gx);
          const z = bounds.min.z + size.z * (0.2 + 0.2 * gz);
          ray.far = Infinity;
          ray.set(internals.cameraRig.position.clone().set(x, bounds.max.y + 1, z), down);
          const floor = ray.intersectObject(root, true)[0]?.point;
          if (floor === undefined) continue;
          const eye = floor.clone().setY(floor.y + 64);
          let best = { distance: 0, direction: null };
          for (let turn = 0; turn < 8; turn += 1) {
            const angle = (turn / 8) * Math.PI * 2;
            const direction = down.clone().set(Math.cos(angle), 0, Math.sin(angle));
            ray.set(eye, direction);
            ray.far = 6000;
            const hit = ray.intersectObject(root, true)[0];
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
        ray.far = Infinity;
      }
      // Water draws through the opaque-scene pass only while a surface is in view; under it, its fog applies.
      const water = largestSection((material) => material.water !== null);
      if (water !== null) {
        const [x, y] = [(water.min[0] + water.max[0]) / 2, (water.min[1] + water.max[1]) / 2];
        const surface = water.max[2];
        const reach = Math.max(64, Math.min(320, (water.max[0] - water.min[0]) / 2));
        fixedViews.push(
          sourcePose('water-above', [x - reach, y - reach, surface + 96], [x, y, surface]),
          sourcePose('water-grazing', [x - reach, y, surface + 8], [x + reach, y, surface]),
          sourcePose('water-under', [x, y, surface - 12], [x + reach, y, surface - 24]),
        );
      }
      const foliage = largestSection((material) => material.response?.effects?.foliage != null);
      if (foliage !== null) {
        const centre = [0, 1, 2].map((axis) => (foliage.min[axis] + foliage.max[axis]) / 2);
        const reach = Math.max(96, Math.min(320, foliage.max[0] - foliage.min[0]));
        fixedViews.push(
          sourcePose('foliage-near', [centre[0] - reach, centre[1] - reach / 2, centre[2] + 32], centre),
          sourcePose('foliage-inside', centre, [centre[0] + reach, centre[1], centre[2]]),
        );
      }
    }
    for (const fixed of fixedViews) {
      pose(fixed);
      await timeFrames(fixed.label);
    }

    // Every material the map's scenes draw, by the programs Three linked for it.
    const materialsBy = new Map();
    const sceneRoots = [internals.scene, objects?.background?.scene, objects?.background?.feathered, objects?.occluders];
    for (const sceneRoot of sceneRoots) sceneRoot?.traverse((object) => {
      for (const material of [object.material ?? []].flat()) {
        const properties = renderer.properties.get(material);
        for (const program of new Set([properties.currentProgram, ...(properties.programs?.values() ?? [])])) {
          if (program === undefined) continue;
          if (!materialsBy.has(program)) materialsBy.set(program, new Set());
          materialsBy.get(program).add(material);
        }
      }
    });
    /** The source lines an info log's `ERROR: 0:<line>:` entries name, with two lines of context. */
    const errorLines = (source, log) => {
      const lines = source.split('\n');
      const named = [...log.matchAll(/ERROR: \d+:(\d+):/g)].map((match) => Number(match[1]));
      return [...new Set(named)].map((line) => lines.slice(Math.max(0, line - 3), line + 2)
        .map((text, offset) => `${Math.max(1, line - 2) + offset === line ? '>' : ' '}${Math.max(1, line - 2) + offset}: ${text}`).join('\n')).join('\n---\n');
    };
    const programErrors = [];
    const programs = renderer.info.programs ?? [];
    for (const program of programs) {
      const linked = gl.getProgramParameter(program.program, gl.LINK_STATUS);
      if (linked !== false && program.diagnostics?.runnable !== false) continue;
      const shaders = (gl.getAttachedShaders(program.program) ?? []).map((shader) => {
        const kind = gl.getShaderParameter(shader, gl.SHADER_TYPE) === gl.VERTEX_SHADER ? 'vertex' : 'fragment';
        const log = (gl.getShaderInfoLog(shader) ?? '').trim();
        const source = gl.getShaderSource(shader) ?? '';
        return { kind, compiled: gl.getShaderParameter(shader, gl.COMPILE_STATUS), log, lines: log === '' ? '' : errorLines(source, log),
          defines: source.split('\n').filter((line) => line.startsWith('#define ')) };
      });
      const diagnostics = program.diagnostics;
      programErrors.push({
        name: program.name,
        type: program.type,
        programLog: (gl.getProgramInfoLog(program.program) ?? diagnostics?.programLog ?? '').trim(),
        vertexLog: diagnostics?.vertexShader.log,
        fragmentLog: diagnostics?.fragmentShader.log,
        shaders,
        materials: [...(materialsBy.get(program) ?? [])].map((material) => ({
          type: material.type,
          name: material.name,
          defines: material.defines ?? {},
          surfaceProgram: surfaceProgram(material),
          transparent: material.transparent,
          side: material.side,
        })),
        cacheKey: program.cacheKey.slice(0, 400),
      });
    }

    // The opaque sort numbers the surfaces' shader variants (mapSceneObjects surfaceProgram) as Three links
    // them: among the surfaces it sorts, each number must name one linked program, and each program one number.
    const linkedBy = new Map();
    const numberedBy = new Map();
    for (const sceneRoot of [root, objects?.background?.scene]) sceneRoot?.traverse((object) => {
      if (object.material === undefined || Array.isArray(object.material)) return;
      const number = surfaceProgram(object.material);
      if (number === 0 || object.material.transparent) return;
      const program = renderer.properties.get(object.material).currentProgram;
      if (program === undefined) return;
      if (!linkedBy.has(number)) linkedBy.set(number, new Set());
      if (!numberedBy.has(program)) numberedBy.set(program, new Set());
      linkedBy.get(number).add(program);
      numberedBy.get(program).add(number);
    });
    // Three's program key is its parameters joined by commas: name the ones that differ.
    const keyDifference = (linked) => {
      const [first, ...others] = [...linked].map((program) => program.cacheKey.split(','));
      const differing = first.flatMap((part, index) => others.some((key) => key[index] !== part) ? [index] : []);
      return differing.map((index) => `#${index} ${[first, ...others].map((key) => key[index]).join(' / ')}`).join('; ');
    };
    harnessProblems.push(
      ...[...linkedBy].filter(([, linked]) => linked.size > 1)
        .map(([number, linked]) => `surface program ${number} links ${linked.size} programs (key ${keyDifference(linked)})`),
      ...[...numberedBy].filter(([, numbers]) => numbers.size > 1).map(([, numbers]) => `one program numbered ${[...numbers].join(', ')}`),
    );
    if (lost) harnessProblems.push('the WebGL context was lost');
    if (drawable && programs.length === 0) harnessProblems.push('no program was linked');
    for (const drawn of views) if (drawn.drawCalls === 0) harnessProblems.push(`view ${drawn.label} drew nothing`);
    if (map.batches.some((batch) => map.materials[batch.material]?.water != null) && !views.some((drawn) => drawn.label.startsWith('water'))) {
      harnessProblems.push('the map has water but no water view was drawn');
    }

    const info = renderer.info;
    const stats = {
      drawable,
      bytes: bytes.byteLength,
      probes: probes?.length ?? null,
      fetchMs: Number((decodeStarted - fetchStarted).toFixed(1)),
      decodeMs: Number(decodeMs.toFixed(1)),
      linkMs: Number(linkMs.toFixed(1)),
      firstFrameMs: Number(firstFrameMs.toFixed(1)),
      checkShaderErrors: renderer.debug.checkShaderErrors,
      programs: programs.length,
      opaqueSurfacePrograms: linkedBy.size,
      geometries: info.memory.geometries,
      textures: info.memory.textures,
      views,
      fixedViews,
      programErrors,
      harnessProblems,
    };
    view.dispose();
    return stats;
  }, { url: scene.url, probesUrl: scene.probesUrl, frames: options.frames, views: givenViews[scene.name] ?? null });
  const { views, fixedViews, programErrors, harnessProblems, ...summary } = result;
  const sceneProblems = [
    ...problems.slice(before),
    ...programErrors.map((error) => `program "${error.name}" did not link:\n${JSON.stringify(error, null, 2)}`),
    ...harnessProblems,
  ];
  if (!result.drawable) sceneProblems.push('setMap reported the scene as not drawable on this GPU');
  if (sceneProblems.length > 0) failed = true;
  chosenViews[scene.name] = fixedViews;
  console.log(`${scene.name}: ${JSON.stringify(summary)}`);
  for (const drawn of views) console.log(`  ${drawn.label}: ${drawn.drawCalls} draw calls, ${drawn.triangles} triangles, median ${drawn.medianFrameMs} ms/frame`);
  for (const problem of sceneProblems) console.error(`  PROBLEM ${problem}`);
  if (options.out !== null) {
    await mkdir(options.out, { recursive: true });
    for (const drawn of views) {
      if (drawn.image !== '') await writeFile(join(options.out, `${scene.name}-${drawn.label}.png`), Buffer.from(drawn.image.split(',')[1], 'base64'));
    }
  }
  report.scenes.push({ name: scene.name, ...summary, views: views.map(({ image: _image, ...drawn }) => drawn), programErrors, problems: sceneProblems });
}

if (options.out !== null) {
  await mkdir(options.out, { recursive: true });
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
    console.log(`  ${scene.name}: ${['bytes', 'decodeMs', 'linkMs', 'firstFrameMs', 'programs', 'geometries', 'textures'].map(delta).join(', ')}`);
    for (const drawn of scene.views) {
      const earlier = old.views.find((candidate) => candidate.label === drawn.label);
      if (earlier !== undefined) console.log(`    ${drawn.label}: draw calls ${earlier.drawCalls} -> ${drawn.drawCalls}, triangles ${earlier.triangles} -> ${drawn.triangles}, ms ${earlier.medianFrameMs} -> ${drawn.medianFrameMs}`);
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
