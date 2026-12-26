import assert from 'node:assert/strict';
import test from 'node:test';
import { demoSource } from '../src/cstv/demoSource.ts';

test('small adjacent demo reads share a bounded window and survive random seeks', async () => {
  const size = 5 * 1024 * 1024;
  const reads = [];
  const source = demoSource({
    size,
    slice(start, end) {
      reads.push([start, end]);
      return new Blob([new Uint8Array(Math.min(end, size) - start).fill(start % 256)]);
    },
  });
  assert.deepEqual([...await source.read(4, 2)], [4, 4]);
  assert.deepEqual([...await source.read(400, 2)], [4, 4]);
  assert.deepEqual(reads, [[4, 4 + 2 * 1024 * 1024]]);
  assert.equal((await source.read(size - 2, 10)).length, 2);
  assert.equal((await source.read(1000, 5))[0], 232);
  assert.equal(reads.length, 3);
  await assert.rejects(source.read(1000, 1, AbortSignal.abort()), { name: 'AbortError' });
});
