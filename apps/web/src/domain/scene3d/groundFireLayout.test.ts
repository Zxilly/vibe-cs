import { describe, expect, it } from 'vitest';

import { decodeMapScene, type MapScene } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { GroundFireLayout } from './groundFireLayout';
import { GroundFireSurface } from './groundFireSurface';
import type { Point3 } from './sceneMath';

const plane = (x1: number, x2: number, z: number): Point3[] => [[x1, 0, z], [x2, 0, z], [x2, 100, z], [x1, 100, z]];

function mapWith(quads: Point3[][]): MapScene {
  const map = decodeMapScene(mockMapScene());
  const positions = Uint16Array.from(quads.flat(2));
  const indices = Uint16Array.from(quads.flatMap((_, i) => [0, 1, 2, 0, 2, 3].map((n) => i * 4 + n)));
  return {
    ...map, origin: [0, 0, 0], step: [1, 1, 1],
    materials: [{ ...map.materials[0]!, alpha: 'opaque', water: null }],
    batches: [{ ...map.batches[0]!, material: 0, overlay: false, positions, indices, sections: [] }],
  };
}

describe('ground fire contact', () => {
  it('lands on nearby steps and leaves the space below a ledge empty', () => {
    const surface = new GroundFireSurface(mapWith([plane(0, 22, 12), plane(22, 38, 20), plane(38, 55, 68)]));
    expect(surface.land([14, 10, 12], 30, 10)).toBe(20);
    expect(surface.land([14, 10, 12], 45, 10)).toBeNull();
    expect(surface.land([49, 10, 68], 30, 10)).toBeNull();
    expect(surface.land([14, 10, 12], 70, 10)).toBeNull();
  });

  it('blocks a wall between two supported points across a tile boundary', () => {
    const wall: Point3[] = [[128, 0, 0], [128, 100, 0], [128, 100, 90], [128, 0, 90]];
    const surface = new GroundFireSurface(mapWith([plane(95, 165, 10), wall]));
    expect(surface.land([120, 40, 10], 110, 70)).toBe(10);
    expect(surface.land([120, 40, 10], 145, 70)).toBeNull();
    expect(surface.land([145, 70, 10], 120, 40)).toBeNull();
  });

  it('traces the first opaque face of a burst path across tiles', () => {
    const wall: Point3[] = [[128, 0, 0], [128, 100, 0], [128, 100, 90], [128, 0, 90]];
    const surface = new GroundFireSurface(mapWith([plane(95, 165, 10), wall]));
    expect(surface.trace([120, 40, 20], [152, 40, 20])).toBeCloseTo(0.25);
    expect(surface.trace([120, 40, 20], [128, 40, 20])).toBe(1);
    expect(surface.trace([120, 40, 20], [120, 40, 0])).toBeCloseTo(0.5);
    expect(surface.trace([120, 40, 20], [120, 40, 25])).toBeNull();
  });

  it('finds the exposed side of a riser across a tile boundary', () => {
    const riser: Point3[] = [[128, 0, 10], [128, 100, 10], [128, 100, 18], [128, 0, 18]];
    const surface = new GroundFireSurface(mapWith([plane(95, 128, 10), plane(128, 165, 18), riser]));
    const contact = surface.climbContact([120, 40, 10], 145, 40);
    expect(contact?.position).toEqual([119.5, 40, 13]);
    expect(contact?.normal).toEqual([-1, expect.closeTo(0), 0]);
    expect(surface.climbContact([145, 40, 18], 120, 40)).toBeNull();
    expect(surface.climbContact([120, 40, 10], 110, 40)).toBeNull();
  });

  it('drops a climbing contact with no supporting floor on the fire side', () => {
    const ledge: Point3[] = [[128, 0, 0], [128, 100, 0], [128, 100, 90], [128, 0, 90]];
    const surface = new GroundFireSurface(mapWith([plane(95, 117, 10), ledge]));
    expect(surface.climbContact([115, 40, 10], 145, 40)).toBeNull();
  });
});

describe('ground fire snapshot layout', () => {
  const snapshot = { count: 4, positions: Float32Array.of(2, 3, 0, 4, 3, 0, 2, 5, 0, 4, 5, 0),
    normals: Float32Array.of(-1, 0, 0, 1, 0, 0, -1, 0, 0, 1, 0, 0), radii: Float32Array.of(10, 10, 10, 10) };
  const filler = { ...snapshot, opacity: Float32Array.of(1, 1, 1, 1), scratch: Float32Array.of(10, 20, 15, 25) };

  it('deduplicates equal sites on one floor and keeps distinct stacked floors', () => {
    const layout = new GroundFireLayout(snapshot, filler);
    const site: Point3 = [60, 40, 0];
    const single = layout.at([site]);
    expect(single.filler.map((a) => a.radius).toSorted((a, b) => a - b)).toEqual([10, 15, 20, 25]);
    expect(layout.at([site, site])).toEqual(single);
    const floors = layout.at([site, [site[0], site[1], 60]]);
    expect(floors.edge).toHaveLength(single.edge.length * 2);
    expect(new Set(floors.filler.map((a) => a.position[2]))).toEqual(new Set([0, 60]));
  });

  it('reuses the current frame and retraces the same sites when the map changes', () => {
    const layout = new GroundFireLayout(snapshot, filler);
    const sites: Point3[] = [[50, 50, 5]];
    const surface = new GroundFireSurface(mapWith([plane(0, 100, 6)]));
    layout.setSurface(surface);
    const projected = layout.at(sites);
    expect(projected.filler).toHaveLength(4);
    for (const anchor of projected.filler) expect(anchor.position[2]).toBeCloseTo(6);
    expect(layout.at(sites)).toBe(projected);
    layout.setSurface(new GroundFireSurface(mapWith([])));
    expect(layout.at(sites)).toEqual({ edge: [], filler: [] });
    layout.setSurface(undefined);
    expect(layout.at(sites).filler.every((p) => p.position[2] === 5)).toBe(true);
  });

  it('keeps the supported part of a ribbon path that ends at a wall', () => {
    const layout = new GroundFireLayout(snapshot, filler);
    const wall: Point3[] = [[35, 0, 0], [35, 100, 0], [35, 100, 90], [35, 0, 90]];
    layout.setSurface(new GroundFireSurface(mapWith([plane(0, 100, 10), wall])));
    const anchor = { position: [65, 50, 10] as Point3, heading: 0 };
    const path = layout.incendiaryRibbonPath(anchor);
    expect(path).toEqual({ reach: 30, floor: 10 });
    expect(layout.incendiaryRibbonPath(anchor)).toBe(path);
    layout.setSurface(new GroundFireSurface(mapWith([plane(0, 100, 10)])));
    expect(layout.incendiaryRibbonPath(anchor)).toEqual({ reach: 60, floor: 10 });
  });
});
