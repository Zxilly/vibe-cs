import { createReadStream } from 'node:fs';
import { realpath, stat } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Connect, Plugin } from 'vite';

// Serve only the workspace owner's supplied model directory on loopback.
// Never copy these files into public/, dist/ or a deployment bundle.
const folder = fileURLToPath(new URL('../../../artifacts/watch3d-animations/', import.meta.url));
const wasm = fileURLToPath(new URL('../../../target/wasm32-unknown-unknown/release/watch3d_compositor.wasm', import.meta.url));
const local = new Set(['127.0.0.1', '::1', '::ffff:127.0.0.1']);

const serve: Connect.NextHandleFunction = async (req, res) => {
  const fail = (status: number) => { res.statusCode = status; res.end(); };
  const name = req.url?.split('?')[0].slice(1);
  if (req.method !== 'GET' && req.method !== 'HEAD') return fail(405);
  if (!name || !/^(compositor\.wasm|manifest\.json|[a-z0-9_]+\.glb)$/.test(name)) return fail(404);
  try {
    const requested = name === 'compositor.wasm' ? wasm : resolve(folder, name);
    const file = await realpath(requested);
    if (dirname(file) !== await realpath(dirname(requested))) return fail(404);
    const info = await stat(file);
    if (!info.isFile()) return fail(404);
    res.setHeader('Content-Length', info.size);
    res.setHeader('Content-Type', name === 'compositor.wasm' ? 'application/wasm'
      : name.endsWith('.json') ? 'application/json' : 'model/gltf-binary');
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
    middlewares.use('/__watch3d-rigs', (req, res, next) => {
      const { host, origin } = req.headers;
      const scheme = 'encrypted' in req.socket && req.socket.encrypted ? 'https://' : 'http://';
      res.setHeader('Cache-Control', 'private, no-store');
      res.setHeader('Cross-Origin-Resource-Policy', 'same-origin');
      if (!local.has(req.socket.remoteAddress ?? '') ||
          !/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(host ?? '') ||
          (req.headers['sec-fetch-site'] && req.headers['sec-fetch-site'] !== 'same-origin') ||
          (origin !== undefined && origin !== scheme + host)) {
        res.writeHead(403).end();
        return;
      }
      return serve(req, res, next);
    });
  };
  return { name: 'watch3d-local-rigs', configureServer: register, configurePreviewServer: register };
}
