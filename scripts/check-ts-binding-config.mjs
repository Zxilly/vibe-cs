/** Verify ts-rs export directory isolation and quiet Serde compatibility feature flags. */
import fs from 'node:fs';
import path from 'node:path';
import { isMain, run, workspaceRoot } from './rust-env.mjs';

export function checkTsBindingConfig() {
  const cargoConfig = fs.readFileSync(path.join(workspaceRoot, '.cargo', 'config.toml'), 'utf8');
  if (
    !/TS_RS_EXPORT_DIR\s*=\s*\{\s*value\s*=\s*"target\/ts-rs-test-output"\s*,\s*relative\s*=\s*true\s*\}/u.test(
      cargoConfig,
    )
  ) {
    throw new Error(
      'Ordinary cargo tests must export ts-rs output into the ignored workspace ' +
        'target/ts-rs-test-output directory. Keep checked-in binding writes exclusive to ' +
        'scripts/generate-ts-bindings.mjs.',
    );
  }

  const result = run('cargo', ['tree', '-e', 'features', '-i', 'ts-rs'], {
    allowFailure: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  });
  const featureTree = `${result.stdout ?? ''}${result.stderr ?? ''}`;
  if (result.status !== 0) {
    throw new Error(`cargo tree could not resolve the ts-rs feature graph.\n${featureTree}`);
  }

  const missingFeatures = ['serde-compat', 'no-serde-warnings'].filter(
    (feature) => !featureTree.includes(`ts-rs feature "${feature}"`),
  );
  if (missingFeatures.length > 0) {
    throw new Error(
      `The TypeScript binding toolchain is missing required ts-rs features: ${missingFeatures.join(', ')}.\n\n` +
        'ts-rs intentionally prints compiler-like diagnostics for unsupported Serde ' +
        'attributes even when those attributes do not affect the generated TypeScript ' +
        'shape. Keep serde-compat enabled for supported shape attributes, and enable ' +
        'no-serde-warnings on the workspace dependency so every binding-producing crate ' +
        'uses the same accurate, quiet configuration.',
    );
  }

  console.log('ts-rs binding path and feature configuration passed');
}

if (isMain(import.meta.url)) {
  checkTsBindingConfig();
}
