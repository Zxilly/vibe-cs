// Requires rustup target add wasm32-unknown-unknown and clang + llvm-ar for zstd.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { createRenderer } from '../src/renderer/viewmodel/compose.ts';

const root = new URL('../../../', import.meta.url);
const target = 'wasm32-unknown-unknown';
const output = fileURLToPath(new URL(`target/${target}/release/watch3d_compositor.wasm`, root));
execFileSync('cargo', [
  'build', '--locked', '--release', '--target', target, '--target-dir', 'target', '-p', 'watch3d-compositor',
], { cwd: root, stdio: 'inherit' });

// Exercise the actual worker ABI before publishing. A tiny made-up schema
// resolves two deliberately missing models without a local installation.
const schema = Buffer.from(`"items_game" {
  "prefabs" {} "paint_kits" {}
  "items" {
    "7" { "name" "weapon" "model_player" "weapons/models/Fixture.vmdl" }
    "8" { "name" "agent" "model_player" "agents/models/fixture.vmdl" }
  }
}`);
const weapon = 'weapons/models/fixture.vmdl_c';
const agent = 'agents/models/fixture.vmdl_c';
const definitions = 'scripts/items/items_game.txt';
const reads = [];
const render = createRenderer(await WebAssembly.compile(await readFile(output)), {
  read(path) {
    reads.push(path);
    if (reads.length === 1) throw Error('Transient read failure');
    return path === definitions ? schema : undefined;
  },
});
const paint = { kit: 3, seed: 42, wear: 0.123 };
const request = JSON.stringify({ kind: 'weapon', item: 7, paint, stickers: [] });
assert.throws(() => render('{"kind":"weapon","item":7,"stickers":[]}'), /no weapon cosmetics/);
assert.throws(() => render(request), /Transient read failure/);
assert.throws(() => render(request), error => error.message.includes(weapon));
assert.throws(() => render(JSON.stringify({ kind: 'gloves', item: 9, agent: 8, paint })),
  error => error.message.includes(agent));
assert.deepEqual(reads, [definitions, definitions, weapon, agent]);
console.log(`Verified ${output}`);
