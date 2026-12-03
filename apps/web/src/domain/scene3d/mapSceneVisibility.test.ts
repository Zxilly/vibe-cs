import { BufferGeometry, Float32BufferAttribute, Mesh, MeshBasicMaterial, PerspectiveCamera } from 'three';
import { describe, expect, it } from 'vitest';

import type { MapVisibility } from '../../data/mapSceneBinary';
import { mapPvsQuery, mapVisibility } from './mapSceneVisibility';

describe('Source voxel visibility', () => {
  const nodes = new Uint32Array(18);
  nodes[0] = 2; // The root's eight children start at node 1.
  nodes.fill(1, 2);
  nodes[3] = 3;
  const volume: MapVisibility = {
    min: [0, 0, 0], max: [8, 8, 8], gridSize: 1, clusterCount: 4, rowBytes: 1, skyCluster: 4, sunCluster: 5,
    nodes, regions: new Uint32Array([1 | 0x8000, 0, 2, 1 << 8, 3, 2 << 8]),
    masks: new Uint32Array([1, 1 << 6, 0, 1 << 31, 0, 1 << 6]),
    rows: new Uint8Array([15, 3, 5, 9, 15, 15]), memberships: new Uint16Array(),
  };

  it('walks the octants and selects occupancy bits on both sides of the mask', () => {
    const row = mapPvsQuery(volume);
    expect(row(0.5, 0.5, 0.5)).toEqual(new Uint8Array([3]));
    expect(row(3.5, 3.5, 3.5)).toEqual(new Uint8Array([5]));
    expect(row(2.5, 1.5, 2.5)).toEqual(new Uint8Array([11]));
    expect(row(2.8, 1.8, 2.8)).toBe(row(2.5, 1.5, 2.5));
    expect(row(0.5, 0.5, 0.5)).toEqual(new Uint8Array([3]));
  });

  it('falls back for cameras in empty voxels, unassigned leaves or outside the bake', () => {
    const row = mapPvsQuery(volume);
    expect(row(1.5, 1.5, 1.5)).toBeNull();
    expect(row(7, 7, 7)).toBeNull();
    expect(row(-0.01, 0, 0)).toBeNull();
    expect(row(3, 4, 9)).toBeNull();
    expect(row(Number.NaN, 0, 0)).toBeNull();
  });

  it('restores normal Three visibility for a surface tracked only by PVS', () => {
    const geometry = new BufferGeometry()
      .setAttribute('position', new Float32BufferAttribute([0, 0, -2, 1, 0, -2, 0, 1, -2], 3))
      .setIndex([0, 1, 2]);
    geometry.computeBoundingBox();
    const material = new MeshBasicMaterial();
    const mesh = new Mesh(geometry, [material]);
    const view = mapVisibility([{ mesh, sections: [], pvsOnly: true, visibilityRuns: new Uint32Array([3, 0, 1]) }],
      null, { ...volume, memberships: new Uint16Array([2]) });
    const camera = new PerspectiveCamera(60, 1, 0.1, 100);
    camera.position.set(0.5, 0.5, -0.5);
    view(camera);
    expect(mesh.visible).toBe(false);
    expect(mesh.frustumCulled).toBe(false);
    camera.position.z = -10;
    view(camera);
    expect(mesh.visible).toBe(true);
    expect(mesh.frustumCulled).toBe(true);
    expect(mesh.geometry.groups).toEqual([{ start: 0, count: 3, materialIndex: 0 }]);
    geometry.dispose();
    material.dispose();
  });
});
