/** Build the isolated demo-worker sidecar, publish it under Tauri's target-triple name, and record its SHA-256. */
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import {
  copyFileAtomically,
  isMain,
  run,
  sha256File,
  workspaceRoot,
  writeFileAtomically,
} from './rust-env.mjs';

export function buildDemoWorkerSidecar() {
  const hostResult = run('rustc', ['--print', 'host-tuple'], {
    stdio: ['ignore', 'pipe', 'inherit'],
    encoding: 'utf8',
  });
  const targetTriple = hostResult.stdout.trim();
  if (!targetTriple) {
    throw new Error('Unable to resolve the Rust host tuple for the demo worker sidecar.');
  }

  const exeSuffix = process.platform === 'win32' ? '.exe' : '';
  const binaryName = `vibe-cs-demo-worker-${targetTriple}${exeSuffix}`;
  const binaryDirectory = path.join(workspaceRoot, 'apps', 'desktop', 'src-tauri', 'binaries');
  const builtBinary = path.join(workspaceRoot, 'target', 'release', `vibe-cs-demo-worker${exeSuffix}`);
  const publishedBinary = path.join(binaryDirectory, binaryName);
  const publishedHash = `${publishedBinary}.sha256`;
  const developmentBinary = path.join(workspaceRoot, 'target', 'debug', `vibe-cs-demo-worker${exeSuffix}`);

  run('cargo', ['build', '--release', '--locked', '-p', 'vibe-cs-demo-worker']);

  fs.mkdirSync(binaryDirectory, { recursive: true });
  fs.mkdirSync(path.dirname(developmentBinary), { recursive: true });
  copyFileAtomically(builtBinary, publishedBinary);

  const digest = sha256File(publishedBinary);
  writeFileAtomically(publishedHash, `${digest}\n`, 'ascii');
  copyFileAtomically(publishedBinary, developmentBinary);

  console.log(`Published ${publishedBinary}`);
}

if (isMain(import.meta.url)) {
  buildDemoWorkerSidecar();
}
