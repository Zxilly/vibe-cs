import {
  Color, Group, InstancedMesh, Matrix4, Mesh, MeshBasicMaterial, MeshPhysicalMaterial,
  MeshStandardMaterial, PlaneGeometry,
} from 'three';
import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';
import { MAP_WIDTH, TABLE_WIDTH } from './coords';
import { paintedTexture } from './resources';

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

function blueprint() {
  return paintedTexture(1536, 1536, (ctx) => {
    ctx.scale(128, 128);
    ctx.fillStyle = '#142731';
    ctx.fillRect(0, 0, 12, 12);
    ctx.translate(6, 6);
    for (let i = -24; i <= 24; i++) {
      ctx.fillStyle = i % 4 === 0 ? '#325160' : '#203a47';
      ctx.fillRect(i / 4, -6, 0.012, 12);
      ctx.fillRect(-6, i / 4, 12, 0.012);
      for (let side = 0; side < 4; side++) {
        ctx.rotate(Math.PI / 2);
        ctx.fillStyle = '#74949b';
        ctx.fillRect(i / 4, -5.94, 0.018, i % 4 === 0 ? 0.15 : 0.065);
      }
    }
    ctx.lineWidth = 0.035;
    ctx.font = 'bold 0.66px monospace';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    for (const side of [-1, 1]) {
      const x = side * 3.45, y = -side * 2.1;
      ctx.strokeStyle = ctx.fillStyle = side === 1 ? '#ffb65c' : '#4bdacf';
      ctx.globalAlpha = 0.14;
      ctx.fillRect(x - 1.02, y - 1.02, 2.04, 2.04);
      ctx.globalAlpha = 1;
      ctx.strokeRect(x - 1.02, y - 1.02, 2.04, 2.04);
      ctx.fillText(side === 1 ? 'A' : 'B', x, y);
      ctx.beginPath();
      ctx.setLineDash([0.11, 0.08]);
      ctx.moveTo(x, y + side * 1.04);
      ctx.lineTo(x, 0);
      ctx.lineTo(0, 0);
      ctx.stroke();
      ctx.setLineDash([]);
    }
  });
}

// Original mirrored practice layout. All blocks share a draw call and a beveled cap.
export function createPlaceholder() {
  const arena = new Group();
  const floor = new Mesh(new PlaneGeometry(MAP_WIDTH, MAP_WIDTH),
    new MeshStandardMaterial({ map: blueprint(), roughness: 0.78 }));
  floor.rotation.x = -Math.PI / 2;
  floor.receiveShadow = true;
  arena.add(floor);
  const layout = [ // center x/z, footprint, height
    [-4.65, -5.35, 2, 0.52, 0.45], [-2.4, -5.35, 1.65, 0.52, 0.45],
    [1.15, -5.35, 3.25, 0.52, 0.34], [4.6, -5.35, 2.1, 0.52, 0.48],
    [-5.36, -3.65, 0.54, 2.7, 0.44], [-5.36, -0.36, 0.54, 1.95, 0.39],
    [-5.36, 2.4, 0.54, 2.1, 0.5], [-5.36, 4.68, 0.54, 0.76, 0.35],
    [-3.65, -3.55, 1.25, 1.14, 0.7], [-3.32, -2.02, 1.9, 0.5, 0.5],
    [-2.62, -1.34, 0.5, 0.8, 0.36], [-2.85, 0.88, 1.18, 0.42, 0.36],
    [-1.45, -3.12, 0.68, 2.28, 0.55], [-0.34, -3.9, 1.36, 0.72, 0.47],
    [1.45, -4.13, 0.7, 1.55, 0.32], [3.56, -3.82, 1.64, 0.42, 0.45],
    [1.44, -1.97, 0.66, 1.9, 0.59], [0.42, -1.28, 1.3, 0.54, 0.46],
    [1.58, -0.18, 0.42, 0.42, 0.31], [4.46, -0.26, 0.48, 1.4, 0.32],
    [0.32, -2.52, 0.58, 0.58, 0.27], [0.13, -4.62, 0.42, 0.42, 0.28],
  ];
  const walls = new InstancedMesh(new RoundedBoxGeometry(1, 1, 1, 1, 0.05),
    new MeshStandardMaterial({ roughness: 0.65, metalness: 0.22 }), layout.length * 4);
  const matrix = new Matrix4();
  let index = 0;
  for (const sign of [-1, 1]) {
    for (const [x, z, w, d, h] of layout) {
      walls.setMatrixAt(index, matrix.makeScale(w, h, d).setPosition(x * sign, h / 2, z * sign));
      walls.setColorAt(index++, new Color(0x39505e));
      walls.setMatrixAt(index, matrix.makeScale(w - 0.065, 0.035, d - 0.065)
        .setPosition(x * sign, h, z * sign));
      walls.setColorAt(index++, new Color(h < 0.32 ? 0x967151 : 0x77909c));
    }
  }
  walls.castShadow = walls.receiveShadow = true;
  walls.scale.setScalar(MAP_WIDTH / 11.4); // Layout coordinates are authored on an 11.4-unit square.
  arena.add(walls);
  return arena;
}
