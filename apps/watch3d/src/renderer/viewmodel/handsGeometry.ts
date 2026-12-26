import {
  BufferGeometry, Color, DataTexture, Float32BufferAttribute, LinearFilter,
  LinearMipmapLinearFilter, RepeatWrapping, Vector3,
} from 'three';

// Dimensions here are in millimetres. Each section specifies a centre and two
// cross-section radii. A single indexed surface per piece keeps draw calls low.
type Section = [number, number, number, number, number?];
const up = new Vector3(0, 1, 0);
const right = new Vector3(1, 0, 0);
const fabric = 0x44484a, leather = 0x303437, edge = 0x191b1d;
const rubber = 0x515557, thread = 0x9d9e90;

class Shell {
  private readonly vertices: number[] = [];
  private readonly indices: number[] = [];
  private readonly colors: number[] = [];
  private readonly uv: number[] = [];
  private readonly seams: number[] = [];

  loft(color: number, guide: Vector3, path: Section[], sides = 12, folds = false) {
    const tint = new Color(color);
    const centres = path.map(([x, y, z]) => new Vector3(x, y, z));
    const across = guide.clone(), around = new Vector3(), tangent = new Vector3();
    const point = new Vector3();
    let distance = 0;
    for (let i = 0; i < path.length; i++) {
      const [, , , width, height = width] = path[i];
      const c = centres[i];
      if (i) distance += c.distanceTo(centres[i - 1]);
      tangent.subVectors(centres[Math.min(path.length - 1, i + 1)], centres[Math.max(0, i - 1)]).normalize();
      around.crossVectors(tangent, across).normalize();
      across.crossVectors(around, tangent).normalize();
      const start = this.vertices.length / 3;
      this.seams.push(start, start + sides);
      for (let j = 0; j <= sides; j++) {
        const angle = j / sides * 2 * Math.PI;
        const fold = folds ? .037 * Math.cos(3 * angle + i * .6) + .03 * Math.sin(5 * angle - i) : 0;
        point.copy(c).addScaledVector(across, Math.cos(angle) * width * (1 + fold))
          .addScaledVector(around, Math.sin(angle) * height * (1 + fold));
        if (folds) {
          const variation = Math.sin(2 * angle + i * .39) * 10 + Math.cos(angle - i * .26) * 8;
          point.z += variation * Math.min(1, i * .2);
        }
        this.vertices.push(point.x * .001, point.y * .001, point.z * .001);
        const shade = (i === 0 || i === path.length - 1 ? .60 : 1) + fold * 3.1;
        this.colors.push(tint.r * shade, tint.g * shade, tint.b * shade);
        this.uv.push(j / sides * (folds ? 6 : 1.5), distance / 48);
        if (i && j) {
          const d = start + j, a = d - sides - 2;
          this.indices.push(a, a + 1, d - 1, a + 1, d, d - 1);
        }
      }
      if (!i || i === path.length - 1) {
        for (let j = 1; j < sides - 1; j++) {
          if (i) this.indices.push(start, start + j, start + j + 1);
          else this.indices.push(start, start + j + 1, start + j);
        }
      }
    }
  }

  geometry() {
    const geometry = new BufferGeometry();
    geometry.setAttribute('position', new Float32BufferAttribute(this.vertices, 3));
    geometry.setAttribute('color', new Float32BufferAttribute(this.colors, 3));
    geometry.setAttribute('uv', new Float32BufferAttribute(this.uv, 2));
    geometry.setIndex(this.indices);
    geometry.computeVertexNormals();
    const normal = geometry.attributes.normal;
    const a = new Vector3(), b = new Vector3();
    for (let i = 0; i < this.seams.length; i += 2) {
      const u = this.seams[i], v = this.seams[i + 1];
      a.fromBufferAttribute(normal, u).add(b.fromBufferAttribute(normal, v)).normalize();
      normal.setXYZ(u, a.x, a.y, a.z);
      normal.setXYZ(v, a.x, a.y, a.z);
    }
    return geometry;
  }
}

// A close-up cloth weave. Mipmaps keep the pattern stable during movement.
export function clothTexture() {
  const size = 128;
  const data = new Uint8Array(size * size * 4);
  let seed = 511;
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const tone = 192 + (seed >>> 26) - ((x + y * 2) % 4 === 0 ? 52 : 0);
    const i = (x + size * y) * 4;
    data[i] = data[i + 1] = data[i + 2] = tone;
    data[i + 3] = 255;
  }
  const texture = new DataTexture(data, size, size);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.magFilter = LinearFilter;
  texture.generateMipmaps = true;
  texture.needsUpdate = true;
  return texture;
}

type Shape = 'grip' | 'trigger' | 'pull' | 'guard';

function glove(shape: Shape) {
  const shell = new Shell();
  const open = shape === 'guard';
  // Metacarpals, thumb mound and a padded heel cover the backstrap.
  shell.loft(fabric, right, [
    [18, -50, 13, 2, 3], [19, -46, 10, 11, 21], [22, -35, 5, 15, 34],
    [23, -19, 4, 16, 39], [24, 4, 3, 16, 39], [24, 20, 5, 14, 35],
    [22, 30, 3, 11, 29], [22, 36, 5, 4, 13], [21, 37, 6, 1, 1],
  ], 20);
  shell.loft(leather, right, [
    [14, -42, 21, 3], [14, -35, 23, 15, 18], [17, -22, 27, 22, 24],
    [14, -7, 31, 24, 19], [10, 10, 29, 20, 16], [8, 21, 28, 12], [10, 26, 28, 2],
  ], 16);
  // Non-slip pads on the inside surface, visible as the guard hand opens.
  shell.loft(leather, right, [
    [16, -42, -6, 2], [12, -35, -7, 6, 14], [9, -19, -10, 6, 16],
    [9, -4, -12, 5, 14], [11, 14, -12, 5, 13], [13, 23, -12, 2],
  ]);
  shell.loft(edge, right, [
    [15, -38, 7, 1], [10, -26, 4, 5, 4], [9, -15, 2, 5, 3],
    [8, -4, -1, 4, 3], [11, 15, -2, 2],
  ]);
  // Each digit is lofted through its own knuckles. Fixed topology lets
  // a relaxed guard and both trigger poses share one morphable mesh.
  for (let i = 0; i < 4; i++) {
    const y = 28 - i * 20, r = [10.7, 11.4, 11, 10.1][i];
    const f = i === 3 ? .83 : 1;
    const angle = (1.5 - i) * 1.8;
    const trigger = !i && (shape === 'trigger' || shape === 'pull');
    const bend = shape === 'pull' ? 9 : 0;
    const curl = shape === 'grip' ? 13 : 3;
    const path: Section[] = [
      [25, y, -8, 8], [25, y, -18, r * 1.12], [23, y, -25, r * 1.05],
    ];
    if (open) path.push(
      [21, y + angle, -39 * f, r], [19, y + angle, -44 * f, r * .95], [15, y + angle, -49 * f, r],
      [6, y + angle, -55 * f, r * .96], [-2, y + angle, -57 * f, r * .91],
      [-15, y + angle, -55 * f, r * .91], [-21, y + angle, -52 * f, r * .79],
      [-24, y + angle, -49 * f, r * .49], [-25, y + angle, -48 * f, .8],
    );
    else if (trigger) path.push(
      [22, y + 3, -46 + bend * .5, r], [20, y + 4, -53 + bend * .6, r * .94],
      [18, y + 4, -57 + bend * .7, r], [9, y + 4, -60 + bend, r * .95],
      [4, y + 4, -58 + bend, r * .86], [-3, y + 4, -51 + bend, r * .83],
      [-5, y + 4, -46 + bend, r * .76], [-6, y + 4, -43 + bend, r * .42],
      [-6, y + 4, -42 + bend, .6],
    );
    else path.push(
      [17, y, -30 * f, r], [12, y, -31 * f, r * .96], [4, y, -31 * f, r],
      [-13, y, -27 * f, r], [-20, y, -20 * f, r * .95],
      [-23, y, -7 * f + curl * .6, r * .94], [-23, y, 1 + curl, r * .89],
      [-21, y, 6 + curl, r * .53], [-19, y, 7 + curl, .7],
    );
    shell.loft(leather, up, path, 18);
    // Recessed seam where the fingertip panel meets the last joint.
    const [ax, ay, az, ar] = path[7], [bx, by, bz, br] = path[8];
    const seam: Section[] = [.18, .46].map(t => [
      ax + t * (bx - ax), ay + t * (by - ay), az + t * (bz - az), ar + t * (br - ar) + .52,
    ]);
    shell.loft(edge, up, seam, 18);
    // Dorsal knuckle guards with recessed joints and a narrow stitch line.
    shell.loft(rubber, up, [
      [35, y, -25, 2, 1], [36, y, -21, r * .80, 4], [38, y, -9, r * .90, 5],
      [39, y, -1, r * .80, 3], [38, y, 2, r * .58, 2], [37, y, 4, 1],
    ]);
    shell.loft(thread, up, [[40, y, -19, .3], [42, y, -10, .65], [42, y, -4, .3]], 5);
  }
  const tip = open ? 16 : 0;
  shell.loft(leather, up, [
    [20, 1, 29, 7], [12, 9, 32, 16], [-1, 17, 33, 15], [-11, 22, 30, 13],
    [-21, 25, 20, 12], [-24 - tip * .35, 27 + tip * .35, 9, 11.5],
    [-25 - tip * .7, 29 + tip * .6, -5, 11], [-24 - tip, 29 + tip * .6, -12, 9],
    [-23 - tip, 29 + tip * .6, -16, 5], [-23 - tip, 30 + tip * .6, -17, .7],
  ], 20);
  shell.loft(rubber, up, [
    [9, 15, 44, 1], [1, 21, 46, 7, 2], [-10, 26, 42, 8, 3],
    [-21, 30, 35, 7, 2], [-25, 31, 27, 1],
  ]);
  // Stitching and the overlapping leather at the thumb joint remain
  // visible from behind the sights.
  shell.loft(thread, up, [[9, 19, 43, .3], [0, 24, 47, .72], [-10, 29, 44, .72],
    [-20, 32, 37, .72], [-25, 32, 29, .3]], 6);
  shell.loft(edge, up, [
    [-23 - tip * .29, 26 + tip * .3, 11, 12.2], [-24 - tip * .36, 27 + tip * .37, 8, 12.3],
  ], 20);
  shell.loft(fabric, right, [
    [14, -31, 43, 3, 1], [14, -22, 47, 13, 5], [14, -13, 47, 14, 4],
    [14, -8, 46, 12, 3], [14, -2, 45, 1],
  ]);
  return shell.geometry();
}

export function gloveGeometry() {
  const result = glove('grip');
  const shapes = [glove('trigger'), glove('pull'), glove('guard')];
  result.morphAttributes.position = shapes.map(shape => shape.attributes.position);
  result.morphAttributes.normal = shapes.map(shape => shape.attributes.normal);
  return result;
}

export function cuffGeometry() {
  const shell = new Shell();
  shell.loft(leather, right, [
    [0, 0, -26, 10, 14], [0, 0, -14, 26, 32], [0, 0, 0, 34, 38],
    [0, 0, 26, 34, 37], [0, 0, 62, 38, 40], [0, 0, 74, 32, 36],
  ], 24);
  shell.loft(edge, right, [
    [0, 0, 5, 34, 39], [0, 0, 8, 36, 41], [0, 0, 34, 37, 40], [0, 0, 37, 34, 37],
  ], 24);
  shell.loft(fabric, right, [
    [0, 0, 10, 36, 41], [0, 0, 12, 37, 42], [0, 0, 30, 38, 41], [0, 0, 32, 37, 40],
  ], 24);
  for (const z of [12, 30]) {
    shell.loft(thread, right, [
      [0, 0, z - .5, 37, 42], [0, 0, z + .5, 38, 43],
    ], 24);
  }
  // Raised fastener tab over the wrist.
  shell.loft(rubber, up, [[-22, 33, 21, 1], [-18, 38, 21, 3, 9], [-3, 42, 21, 4, 11],
    [14, 41, 21, 4, 11], [20, 38, 21, 3, 9], [24, 33, 21, 1]]);
  return shell.geometry();
}

export function sleeveGeometry() {
  const shell = new Shell();
  const body: Section[] = [];
  // Folded cuffs, loose forearm and curved elbow panels. The elbow
  // sits 300 mm along +Z before the IK stretch is applied.
  const widths = [38, 40, 41, 43, 44, 48, 51, 51, 49, 47, 50, 55, 56, 55, 51,
    52, 57, 59, 58, 55, 54, 58, 61, 59, 57, 60, 62, 62, 61, 59, 58, 50, 27, 1];
  widths.forEach((w, i) => body.push([0, 0, 43 + i * 8.9, w, w * .98]));
  shell.loft(0xebebeb, right, body, 24, true);
  shell.loft(0x999999, right, [
    [0, 0, 33, 34, 37], [0, 0, 35, 41, 43], [0, 0, 39, 45, 47],
    [0, 0, 55, 46, 48], [0, 0, 59, 47, 49], [0, 0, 64, 44, 46],
  ], 32);
  shell.loft(0x727272, right, [
    [0, 0, 58, 46, 48], [0, 0, 60, 48, 50], [0, 0, 65, 48, 50], [0, 0, 68, 44, 46],
  ], 32);
  shell.loft(0xe6e6e6, right, [
    [0, 0, 40, 45, 47], [0, 0, 40.5, 45.5, 47.5], [0, 0, 41, 45, 47],
  ], 24);
  return shell.geometry();
}
