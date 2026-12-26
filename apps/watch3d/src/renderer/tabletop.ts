import { Group, Mesh, MeshBasicMaterial, MeshPhysicalMaterial, MeshStandardMaterial } from 'three';
import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';
import { TABLE_WIDTH } from './coords';

export function createPlinth() {
  const table = new Group();
  const glass = new Mesh(new RoundedBoxGeometry(TABLE_WIDTH, 0.30, TABLE_WIDTH, 4, 0.1),
    new MeshPhysicalMaterial({ color: 0x151619, roughness: 0.24, metalness: 0.08, transmission: 0.42,
      thickness: 0.36, ior: 1.45, clearcoat: 0.6, clearcoatRoughness: 0.22 }));
  glass.position.y = -0.26;
  const base = new Mesh(new RoundedBoxGeometry(TABLE_WIDTH - 0.14, 0.12, TABLE_WIDTH - 0.14, 3, 0.06),
    new MeshStandardMaterial({ color: 0x101114, metalness: 0.55, roughness: 0.45 }));
  base.position.y = -0.47;
  const edge = new Mesh(new RoundedBoxGeometry(TABLE_WIDTH - 0.04, 0.022, TABLE_WIDTH - 0.04, 2, 0.011),
    new MeshBasicMaterial({ color: 0x35373d }));
  edge.position.y = -0.37;
  const backing = base.clone();
  backing.position.y = -0.33;
  table.add(glass, base, edge, backing);
  return table;
}
