import { expect, it } from 'vitest';

import { groundFireOutline } from './groundFireOutline';
import type { Point3 } from './sceneMath';

it('keeps the facing edges on separate stair treads eight Source units apart', () => {
  const low: Point3 = [0, 0, 7.75];
  const high: Point3 = [32, 0, 15.75];
  expect(groundFireOutline([low, high])).toEqual([...groundFireOutline([low]), ...groundFireOutline([high])]);
});

it('removes enclosed anchors across a nearly coplanar burning surface', () => {
  const center: Point3 = [0, 0, 0];
  const surrounding: Point3[] = [[30, 0, 0.5], [0, 30, 0], [-30, 0, -0.5], [0, -30, 0]];
  const flames = [center, ...surrounding];
  const outline = groundFireOutline(flames);
  expect(outline.length).toBeGreaterThan(0);
  for (const { position: [x, y] } of outline) {
    expect(Math.hypot(x, y)).toBeGreaterThan(30);
    for (const [fx, fy] of flames) expect(Math.hypot(x - fx, y - fy)).toBeGreaterThanOrEqual(30 - 1e-6);
  }
});

it('emits each coincident footprint once and reuses the layout for the same snapshot', () => {
  const snapshot: Point3[] = [[3, 5, 7], [3, 5, 7]];
  const outline = groundFireOutline(snapshot);
  expect(outline).toEqual(groundFireOutline([snapshot[0]!]));
  expect(groundFireOutline(snapshot)).toBe(outline);
});
