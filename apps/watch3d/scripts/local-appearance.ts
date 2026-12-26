import { execFile, spawn } from 'node:child_process';
import { constants } from 'node:fs';
import { access, readFile, stat } from 'node:fs/promises';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { homedir } from 'node:os';
import { isAbsolute, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const windows = process.platform === 'win32';
const binary = fileURLToPath(new URL('../../../target/release/examples/watch3d_appearance' +
  (windows ? '.exe' : ''), import.meta.url));

async function steamRoots() {
  if (!windows) return ['.steam/steam', '.local/share/Steam', '.var/app/com.valvesoftware.Steam/.local/share/Steam',
    'Library/Application Support/Steam'].map(dir => join(homedir(), dir));
  const roots = new Set<string>();
  const registry = await promisify(execFile)('reg.exe', ['query', 'HKCU\\Software\\Valve\\Steam', '/v', 'SteamPath'],
    { windowsHide: true, timeout: 2500 }).catch(() => undefined);
  const installed = registry?.stdout.match(/SteamPath\s+REG_SZ\s+(.+)/i)?.[1].trim();
  if (installed) roots.add(resolve(installed));
  for (const dir of [process.env['ProgramFiles(x86)'], process.env.ProgramFiles]) {
    if (dir) roots.add(join(dir, 'Steam'));
  }
  return [...roots];
}

function hasGame(root: string) {
  return stat(join(root, 'game/csgo/pak01_dir.vpk')).then(info => info.isFile(), () => false);
}

export async function findGame(roots: string[]) {
  const libraries = new Set(roots);
  for (const root of roots) {
    const text = await readFile(join(root, 'steamapps/libraryfolders.vdf'), 'utf8').catch(() => '');
    for (const match of text.matchAll(/"path"\s+"([^"]+)"/gi)) {
      const path = match[1].replaceAll('\\\\', '\\');
      if (isAbsolute(path)) libraries.add(path);
    }
  }
  for (const library of libraries) {
    const root = join(library, 'steamapps/common/Counter-Strike Global Offensive');
    if (await hasGame(root)) return root;
  }
}

async function discover() {
  const configured = process.env.WATCH3D_CS2_DIR;
  if (configured) return await hasGame(configured) ? resolve(configured) : undefined;
  return findGame(await steamRoots());
}

// The helper accepts only numeric item data on stdin. Its executable and
// sole argument always come from this process, never from the browser.
function render(exe: string, root: string, body: Buffer, res: ServerResponse, done: () => void) {
  const child = spawn(exe, [root], { windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] });
  res.once('close', () => { if (!res.writableEnded) child.kill(); });
  const failed = () => {
    if (res.destroyed || res.writableEnded) return;
    if (res.headersSent) res.destroy();
    else res.writeHead(502).end();
  };
  child.once('error', failed);
  child.stdin.once('error', failed);
  child.stdout.once('error', failed);
  child.once('close', code => {
    if (code !== 0 || !res.headersSent) failed();
    else if (!res.destroyed) res.end();
    done();
  });
  res.setHeader('Content-Type', 'application/octet-stream');
  child.stdout.pipe(res, { end: false });
  child.stdin.end(body);
}

export function localAppearance(exe = binary, locate = discover) {
  let installation: Promise<string | undefined> | undefined;
  let active = 0;
  const waiting = new Set<() => void>();

  return async (req: IncomingMessage, res: ServerResponse) => {
    if (req.method !== 'POST' && req.method !== 'GET') return res.writeHead(405).end();
    // Recheck the binary so a local build can finish after Vite starts.
    const built = await access(exe, constants.X_OK).then(() => true, () => false);
    const root = built ? await (installation ??= locate()) : undefined;
    if (req.method === 'GET') {
      res.setHeader('Content-Type', 'application/json');
      return res.end(JSON.stringify({ available: !!root }));
    }
    if (!root) return res.writeHead(204).end();
    if (req.headers['content-type']?.split(';')[0].trim().toLowerCase() !== 'application/json') {
      return res.writeHead(415).end();
    }
    const chunks: Buffer[] = [];
    let size = 0;
    let body: Buffer;
    try {
      for await (const chunk of req.iterator({ destroyOnReturn: false })) {
        size += chunk.length;
        if (size > 4096) {
          req.resume();
          return res.writeHead(413).end();
        }
        chunks.push(chunk);
      }
      // Rust owns the request schema, range checks and unknown-field rejection.
      body = Buffer.concat(chunks);
      JSON.parse(body.toString('utf8'));
    } catch {
      return res.writeHead(400).end();
    }
    if (res.destroyed) return;
    const start = () => {
      active++;
      render(exe, root, body, res, () => {
        active--;
        const next = waiting.values().next().value;
        if (next) {
          waiting.delete(next);
          next();
        }
      });
    };
    if (active < 2) start();
    else if (waiting.size >= 16) res.writeHead(429).end();
    else {
      waiting.add(start);
      res.once('close', () => waiting.delete(start));
    }
  };
}
