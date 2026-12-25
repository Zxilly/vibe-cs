import assert from 'node:assert/strict';
import test from 'node:test';
import {
  BufferGeometry, InterleavedBuffer, InterleavedBufferAttribute, Mesh, MeshStandardNodeMaterial,
  Uint16BufferAttribute, Uint32BufferAttribute,
} from 'three/webgpu';
import { FloorGeometry } from '../src/renderer/floorGeometry.ts';

const boundary = -495;
const lower = [-772, -768, -700];
const upper = [-495, -416, -400];
const crossing = [-640, -448, -416];

function primitive(triangles, Index = Uint16BufferAttribute) {
  const heights = triangles.flat();
  const data = new Float32Array(heights.flatMap((z, i) => [i % 2, i, z, 0, 0]));
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new InterleavedBufferAttribute(new InterleavedBuffer(data, 5), 3, 0));
  geometry.setIndex(new Index(heights.map((_, i) => i), 1));
  const mesh = new Mesh(geometry, new MeshStandardNodeMaterial());
  mesh.visible = false;
  return mesh;
}

function drawn(mesh) {
  if (!mesh.visible) return [];
  const { drawRange: { start, count }, index } = mesh.geometry;
  return Array.from(index.array.subarray(start, start + count));
}

test('draw ranges keep crossing triangles in both floors with stable order and winding', () => {
  const floors = new FloorGeometry(boundary);
  const mesh = primitive([upper, lower, crossing, lower, [-510, -495, -500], upper]);
  const index = mesh.geometry.index;
  floors.add(mesh);
  const low = [3, 4, 5, 9, 10, 11];
  const shared = [6, 7, 8, 12, 13, 14];
  const high = [0, 1, 2, 15, 16, 17];
  assert.deepEqual(drawn(mesh), [...low, ...shared, ...high]);
  assert.equal(index.version, 1);
  for (let i = 0; i < 3; i++) {
    floors.setRange(-Infinity, boundary);
    assert.deepEqual(drawn(mesh), [...low, ...shared]);
    floors.setRange(boundary, Infinity);
    assert.deepEqual(drawn(mesh), [...shared, ...high]);
    floors.setRange(-Infinity, Infinity);
    assert.deepEqual(drawn(mesh), [...low, ...shared, ...high]);
  }
  assert.equal(mesh.geometry.index, index);
  assert.equal(index.version, 1);
});

test('newly revealed meshes immediately use the selected half-open interval', () => {
  const floors = new FloorGeometry(boundary);
  floors.setRange(-Infinity, boundary);
  const below = primitive([lower]);
  const onPlane = primitive([[boundary, boundary, boundary]]);
  const mixed = primitive([upper, lower], Uint32BufferAttribute);
  for (const mesh of [below, onPlane, mixed]) floors.add(mesh);
  assert.equal(below.visible, true);
  assert.equal(onPlane.visible, false);
  assert.deepEqual(drawn(mixed), [3, 4, 5]);
  floors.setRange(boundary, Infinity);
  assert.equal(below.visible, false);
  assert.equal(onPlane.visible, true);
  assert.deepEqual(drawn(mixed), [0, 1, 2]);
  floors.setRange(-Infinity, Infinity);
  assert.equal(below.visible, true);
  assert.equal(onPlane.visible, true);
  assert.deepEqual(drawn(mixed), [3, 4, 5, 0, 1, 2]);
  assert.equal(below.geometry.index.version, 0);
  assert.equal(onPlane.geometry.index.version, 0);
});

test('transparent and decal meshes retain index order but still use bounds culling', () => {
  const floors = new FloorGeometry(boundary);
  const glass = primitive([upper, lower, crossing]);
  glass.material.transparent = true;
  const decal = primitive([upper, lower, crossing]);
  decal.material.depthWrite = false;
  for (const mesh of [glass, decal]) floors.add(mesh);
  floors.setRange(-Infinity, boundary);
  for (const mesh of [glass, decal]) {
    assert.deepEqual(drawn(mesh), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert.equal(mesh.geometry.index.version, 0);
  }
  floors.setRange(-400, -350);
  assert.equal(glass.visible, true);
  floors.setRange(-399, -350);
  assert.equal(glass.visible, false);
  assert.equal(decal.visible, false);
});

test('single-floor maps skip partitioning and keep the original draw range', () => {
  const floors = new FloorGeometry();
  const mesh = primitive([upper, lower, crossing]);
  floors.add(mesh);
  assert.deepEqual(drawn(mesh), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
  assert.equal(mesh.geometry.index.version, 0);
  assert.deepEqual(mesh.geometry.drawRange, { start: 0, count: Infinity });
  floors.setRange(-200, 400);
  assert.equal(mesh.visible, false);
});
