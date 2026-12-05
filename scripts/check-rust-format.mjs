/** Verify Rust formatting for every non-vendored workspace package. */
import path from 'node:path';
import process from 'node:process';
import { isMain, run, workspaceRoot } from './rust-env.mjs';

export function checkRustFormat() {
  const metadataResult = run('cargo', ['metadata', '--format-version', '1', '--no-deps'], {
    stdio: ['ignore', 'pipe', 'inherit'],
    encoding: 'utf8',
  });
  const metadata = JSON.parse(metadataResult.stdout);
  const workspaceMembers = new Set(metadata.workspace_members ?? []);
  const vendorRoot = path.resolve(workspaceRoot, 'vendor') + path.sep;
  const vendorPrefix = process.platform === 'win32' ? vendorRoot.toLowerCase() : vendorRoot;

  const packages = (metadata.packages ?? [])
    .filter((pkg) => {
      if (!workspaceMembers.has(pkg.id)) return false;
      const manifestPath = path.resolve(pkg.manifest_path);
      const comparable = process.platform === 'win32' ? manifestPath.toLowerCase() : manifestPath;
      return !comparable.startsWith(vendorPrefix);
    })
    .sort((left, right) => left.name.localeCompare(right.name));

  if (packages.length === 0) {
    throw new Error('Cargo metadata did not report any workspace packages.');
  }

  const cargoArgs = ['fmt'];
  for (const pkg of packages) {
    cargoArgs.push('--package', pkg.name);
  }
  cargoArgs.push('--check');

  run('cargo', cargoArgs);
}

if (isMain(import.meta.url)) {
  checkRustFormat();
}
