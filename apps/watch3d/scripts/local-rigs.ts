import { createReadStream } from 'node:fs';
import { realpath, stat } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Connect, Plugin } from 'vite';

// Serve only the workspace owner's supplied model directory on loopback.
// Never copy these files into public/, dist/ or a deployment bundle.
const folder = fileURLToPath(new URL('../../../artifacts/watch3d-animations/', import.meta.url));
const local = new Set(['127.0.0.1', '::1', '::ffff:127.0.0.1']);

const serve: Connect.NextHandleFunction = async (req, res) => {
  const name = req.url?.split('?')[0].slice(1);
  const fail = (status: number) => { res.statusCode = status; res.end(); };
  if (!local.has(req.socket.remoteAddress ?? '') ||
      !/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(req.headers.host ?? '') ||
      (req.headers['sec-fetch-site'] && req.headers['sec-fetch-site'] !== 'same-origin')) return fail(403);
  if (req.method !== 'GET' && req.method !== 'HEAD') return fail(405);
  if (!name || !/^(manifest\.json|[a-z0-9_]+\.glb)$/.test(name)) return fail(404);
  try {
    const file = await realpath(resolve(folder, name));
    if (dirname(file) !== await realpath(folder)) return fail(404);
    const info = await stat(file);
    if (!info.isFile()) return fail(404);
    res.setHeader('Content-Length', info.size);
    res.setHeader('Content-Type', name.endsWith('.json') ? 'application/json' : 'model/gltf-binary');
    res.setHeader('Cache-Control', 'private, no-store');
    res.setHeader('Cross-Origin-Resource-Policy', 'same-origin');
    if (req.method === 'HEAD') return res.end();
    const stream = createReadStream(file);
    res.on('close', () => stream.destroy());
    stream.on('error', () => res.destroy());
    stream.pipe(res);
  } catch {
    fail(404);
  }
};

export function localRigs(): Plugin {
  const register = ({ middlewares }: { middlewares: Connect.Server }) => {
    middlewares.use('/__watch3d-rigs', serve);
  };
  return { name: 'watch3d-local-rigs', configureServer: register, configurePreviewServer: register };
}
