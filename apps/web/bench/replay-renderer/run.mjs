import { execFileSync, spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdir, mkdtemp, readFile, rename, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { parseArgs } from 'node:util';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';

const root = fileURLToPath(new URL('../../', import.meta.url));
const usage = 'node apps/web/bench/replay-renderer/run.mjs --fixture fixture.json --out result.json [--host webview2-runner.exe]';
const { values: options } = parseArgs({ options: {
  fixture: { type: 'string' }, out: { type: 'string' }, host: { type: 'string' }, help: { type: 'boolean' },
} });
if (options.help) {
  console.log(usage);
  process.exit(0);
}
if (!options.fixture || !options.out) throw new Error(usage);

const fixturePath = resolve(options.fixture);
const output = resolve(options.out);
const host = options.host === undefined ? null : resolve(options.host);
const fixtureBytes = await readFile(fixturePath);
const fixture = JSON.parse(fixtureBytes.toString('utf8').replace(/^\uFEFF/, ''));
const inputDir = dirname(fixturePath);
const token = randomUUID();
const route = `/__replay_benchmark/${token}`;
const files = new Map();

function required(condition, field) {
  if (!condition) throw new Error(`Invalid fixture field ${field}`);
}

function integer(value, min, max, field) {
  required(Number.isInteger(value) && value >= min && value <= max, field);
  return value;
}

function number(value, min, max, field) {
  required(Number.isFinite(value) && value >= min && value <= max, field);
  return value;
}

function tuple(value, length, field) {
  required(Array.isArray(value) && value.length === length && value.every(Number.isFinite), field);
  return value;
}

function fixtureFile(id, relative) {
  required(typeof relative === 'string' && relative.length > 0, id);
  const path = resolve(inputDir, relative);
  files.set(id, path);
  return `${route}/files/${id}`;
}

function assetList(items, kind) {
  required(Array.isArray(items), kind);
  const keys = new Set();
  return items.map(({ key, path }, index) => {
    required((kind === 'agents' && Number.isInteger(key) && key > 0) ||
      (typeof key === 'string' && key.length > 0), `${kind}.key`);
    required(!keys.has(key), `${kind}.key (duplicate)`);
    keys.add(key);
    return { key, url: fixtureFile(`${kind}-${index}`, path) };
  });
}

const { camera, orbit, viewport = {}, actorAssets } = fixture;
const position = camera?.position;
const rotation = tuple(camera?.quaternion, 4, 'camera.quaternion');
required(position && [position.x, position.y, position.z].every(Number.isFinite), 'camera.position');
required(Math.abs(Math.hypot(...rotation) - 1) < 1e-3, 'camera.quaternion (expected unit length)');
required(typeof fixture.name === 'string' && fixture.name.trim().length > 0, 'name');
required(fixture.showUtilities === undefined || typeof fixture.showUtilities === 'boolean', 'showUtilities');
const settings = {
  name: fixture.name,
  map: fixtureFile('map', fixture.map),
  replay: fixtureFile('replay', fixture.replay),
  actors: actorAssets === undefined ? null : {
    kit: fixtureFile('kit', actorAssets.kit),
    agents: assetList(actorAssets.agents, 'agents'),
    weapons: assetList(actorAssets.weapons, 'weapons'),
  },
  camera: { position, quaternion: rotation, fov: number(camera.fov, 1, 179, 'camera.fov') },
  orbit: {
    target: tuple(orbit?.target, 3, 'orbit.target'),
    step: number(orbit?.radiansPerFrame, -1, 1, 'orbit.radiansPerFrame'),
  },
  tick: number(fixture.tick, 0, Number.MAX_SAFE_INTEGER, 'tick'),
  tickStep: number(fixture.tickStep ?? 1, 0.001, 64, 'tickStep'),
  viewport: {
    width: integer(viewport.width ?? 1160, 128, 3840, 'viewport.width'),
    height: integer(viewport.height ?? 700, 128, 2160, 'viewport.height'),
    aspect: viewport.aspect === undefined ? null : number(viewport.aspect, 0.25, 4, 'viewport.aspect'),
  },
  showUtilities: fixture.showUtilities ?? true,
  warmup: integer(fixture.warmup ?? 18, 3, 240, 'warmup'),
  samples: integer(fixture.samples ?? 60, 1, 600, 'samples'),
  rounds: integer(fixture.rounds ?? 3, 1, 12, 'rounds'),
};
required(settings.orbit.step !== 0, 'orbit.radiansPerFrame (expected a moving camera)');

const hashes = {};
for (const [id, path] of files) {
  const metadata = await stat(path);
  const { size, mtimeMs } = metadata;
  required(metadata.isFile() && size > 0, `${id} (expected a nonempty file)`);
  const hash = createHash('sha256');
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  hashes[id] = { bytes: size, sha256: hash.digest('hex') };
  files.set(id, { path, size, mtimeMs });
}

const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const git = args => execFileSync('git', args, { cwd: root, maxBuffer: 32 * 1024 * 1024 });
const scope = ['src', 'bench/replay-renderer', 'vite.config.ts', 'package.json', '../../pnpm-lock.yaml'];
const untracked = git(['ls-files', '--others', '--exclude-standard', '-z', '--', ...scope])
  .toString('utf8').split('\0').filter(Boolean).sort();
const untrackedWebSource = Object.fromEntries(await Promise.all(untracked.map(async path =>
  [path, digest(await readFile(resolve(root, path)))])));
const revision = git(['rev-parse', 'HEAD']).toString('utf8').trim();
const webDiffSha256 = digest(git(['diff', '--binary', '--no-ext-diff', '--no-textconv', 'HEAD', '--', ...scope]));
const source = {
  revision,
  changedWebSource: git(['status', '--porcelain', '--untracked-files=all', '--', ...scope]).toString('utf8').trim(),
  webDiffSha256,
  untrackedWebSource,
  webSourceSha256: digest(JSON.stringify([revision, webDiffSha256, untrackedWebSource])),
};
const fixtureSha256 = digest(fixtureBytes);
let accept;
let reject;
const published = new Promise((resolveResult, rejectResult) => { accept = resolveResult; reject = rejectResult; });
process.chdir(root);
const vite = await createServer({
  root,
  cacheDir: 'node_modules/.vite-replay-renderer-bench',
  optimizeDeps: { entries: ['bench/replay-renderer/index.html'] },
  server: { host: '127.0.0.1', port: 0, strictPort: true, hmr: false, ws: false, cors: false, watch: null },
  plugins: [{
    name: 'local-replay-benchmark-files',
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        if (!url.pathname.startsWith(`${route}/`)) return next();
        try {
          if (req.method === 'GET' && url.pathname === `${route}/config`) {
            res.setHeader('Content-Type', 'application/json');
            res.end(JSON.stringify(settings));
          } else if (req.method === 'GET' && url.pathname.startsWith(`${route}/files/`)) {
            const file = files.get(url.pathname.slice(`${route}/files/`.length));
            if (file === undefined) { res.writeHead(404).end(); return; }
            const current = await stat(file.path);
            if (current.size !== file.size || current.mtimeMs !== file.mtimeMs) {
              throw new Error('A benchmark asset changed during the run');
            }
            res.setHeader('Content-Type', 'application/octet-stream');
            res.setHeader('Content-Length', file.size);
            await pipeline(createReadStream(file.path), res);
          } else if (req.method === 'POST' && url.pathname === `${route}/result`) {
            let body = '';
            for await (const chunk of req.setEncoding('utf8')) {
              body += chunk;
              if (body.length > 8 * 1024 * 1024) throw new Error('Benchmark result exceeds 8 MiB');
            }
            const result = JSON.parse(body);
            res.writeHead(204).end();
            if (typeof result.error === 'string') reject(new Error(result.error));
            else accept(result);
          } else res.writeHead(404).end();
        } catch (error) {
          if (error.code === 'ERR_STREAM_PREMATURE_CLOSE' && res.destroyed) return;
          if (!res.headersSent) res.writeHead(500).end(String(error));
          reject(error);
        }
      });
    },
  }],
});

let child;
let scratch;
let cancelled;
function cancel() {
  cancelled = true;
  reject(new Error('Benchmark cancelled'));
}
process.once('SIGINT', cancel);
const timeout = setTimeout(() => reject(new Error('Benchmark did not finish within 10 minutes')), 10 * 60 * 1000);
try {
  await vite.listen();
  const { port } = vite.httpServer.address();
  const url = new URL(`http://127.0.0.1:${port}/bench/replay-renderer/`);
  url.searchParams.set('config', `${route}/config`);
  console.log(url.href);
  let result;
  if (host === null) {
    result = await published;
  } else {
    url.searchParams.set('host', '1');
    scratch = await mkdtemp(join(tmpdir(), 'vibecs-replay-bench-'));
    const nativeOutput = join(scratch, 'native.json');
    child = spawn(host, [url.href, join(scratch, 'profile'), nativeOutput], { stdio: 'inherit' });
    const exited = new Promise((resolveExit, rejectExit) => {
      child.once('error', rejectExit);
      child.once('exit', code => code === 0 ? resolveExit() : rejectExit(new Error(`Benchmark host exited with ${code}`)));
    });
    await Promise.race([exited, published]);
    result = JSON.parse(await readFile(nativeOutput, 'utf8'));
    if (typeof result.error === 'string') throw new Error(result.error);
  }
  if (result.schema !== 1 || result.settings?.name !== settings.name || result.rounds?.length !== 2 * settings.rounds
      || !result.rounds.every(round => round.rows?.length === settings.samples)
      || !result.references?.fixed || !result.references?.moving) {
    throw new Error('Incomplete benchmark result');
  }
  await mkdir(dirname(output), { recursive: true });
  const staging = `${output}.${token}.tmp`;
  try {
    await writeFile(staging, `${JSON.stringify({ ...result, source, fixtureSha256, assets: hashes }, null, 2)}\n`);
    await rename(staging, output);
  } finally {
    await rm(staging, { force: true });
  }
  console.log(`Wrote ${output}`);
} finally {
  clearTimeout(timeout);
  process.removeListener('SIGINT', cancel);
  if (child?.exitCode === null && child.signalCode === null) {
    child.kill();
    await new Promise(resolveExit => child.once('close', resolveExit));
  }
  await vite.close();
  if (scratch !== undefined) await rm(scratch, { recursive: true, force: true, maxRetries: 6, retryDelay: 250 });
  if (cancelled) process.exitCode = 130;
}
