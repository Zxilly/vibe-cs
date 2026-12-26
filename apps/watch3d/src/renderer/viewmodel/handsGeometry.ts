import {
  BufferGeometry, Color, DataTexture, Float32BufferAttribute, LinearFilter,
  LinearMipmapLinearFilter, RepeatWrapping, Vector3,
} from 'three';

// Dimensions here are in millimetres. Each section specifies a centre and two
// cross-section radii. A single indexed surface per piece keeps draw calls low.
type Section = [number, number, number, number, number?];
type Surface = 'sleeve' | 'hem' | 'finger' | 'thumb' | 'band';
const up = new Vector3(0, 1, 0);
const right = new Vector3(1, 0, 0);
const fabric = 0x625e85, leather = 0x51506b, edge = 0x252632;
const rubber = 0x383847, thread = 0xa8a598;

class Shell {
  private readonly vertices: number[] = [];
  private readonly indices: number[] = [];
  private readonly colors: number[] = [];
  private readonly uv: number[] = [];
  private readonly seams: number[] = [];

  loft(color: number, guide: Vector3, path: Section[], sides = 12, surface?: Surface) {
    const tint = new Color(color);
    const centres = path.map(([x, y, z]) => new Vector3(x, y, z));
    const across = guide.clone(), around = new Vector3(), tangent = new Vector3();
    const point = new Vector3();
    const sleeve = surface === 'sleeve', hem = surface === 'hem';
    const digit = surface === 'finger' || surface === 'thumb';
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
        const u = Math.cos(angle), v = Math.sin(angle);
        let relief = 0, shade = i === 0 || i === path.length - 1 ? .66 : 1;
        if (sleeve || hem) {
          // Offset the gathers around the wrist, with a flatter stitched
          // panel on the outside of the forearm and finer folds at the seam.
          const depth = sleeve ? 1 : .38;
          const seam = j === sides / 4 || j === sides * .75;
          relief = depth * (.042 * Math.cos(3 * angle + i * .54) + .038 * Math.sin(5 * angle - i * .8)
            + .019 * Math.sin(9 * angle + i * .32)) - (seam ? .024 : 0);
          shade *= (1 + relief * 2.6) * (seam ? .72 : u > 0 ? 1 : .9);
          if (hem && i === 4) shade *= .8;
        } else if (digit) {
          // The fingers are continuous. Bias the padding towards the back,
          // and press a pair of shallow flex creases into the leather.
          const outer = surface === 'thumb' ? -v : v;
          const crease = i === 4 || i === (surface === 'finger' ? 7 : 6);
          const stitch = j === 3 || j === sides / 2 - 3;
          relief = (crease ? -.066 : 0) + (stitch ? .045 : 0) + .038 * outer;
          shade *= (crease ? .7 : 1) * (stitch ? 1.55 : .94 + .29 * outer);
          if (i > 7 && outer > .45) shade *= 1.16;
        } else if (surface === 'band') {
          relief = .021 * Math.sin(3 * angle + .35) + .016 * Math.cos(5 * angle);
        }
        point.copy(c).addScaledVector(across, u * width * (1 + relief))
          .addScaledVector(around, v * height * (1 + relief));
        if (sleeve || hem) {
          point.z += sleeve ? (Math.sin(2 * angle + i * .37) * 11 + Math.cos(angle - i * .24) * 8)
            * Math.min(1, .3 + i * .16) : Math.sin(2 * angle) * 3 + Math.cos(angle) * 3;
        } else if (surface === 'band') {
          point.z += u * 3 + Math.sin(2 * angle) * 1.5;
        }
        this.vertices.push(point.x * .001, point.y * .001, point.z * .001);
        this.colors.push(tint.r * shade, tint.g * shade, tint.b * shade);
        this.uv.push(j / sides * (sleeve || hem ? 6 : digit ? 1 : 3), distance / 58);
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
export function clothTexture(leather = false) {
  const size = 128;
  const data = new Uint8Array(size * size * 4);
  let seed = 511;
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const grain = seed >>> 26;
    // A coarser crossed weave survives the first few mip levels, where the
    // individual fibres become subpixel on the far side of the cuff.
    const weave = Math.sin((x + y) * Math.PI / 4) * Math.sin((x - y) * Math.PI / 8);
    const tone = leather ? 166 + grain + Math.round(Math.sin((x + 2 * y) * Math.PI / 8) * 16)
      + ((x + y) % 4 === 0 ? -32 : 11)
      : 172 + grain + Math.round(weave * 36) - ((x + y * 2) % 4 === 0 ? 45 : 0);
    const i = (x + size * y) * 4;
    data[i] = data[i + 1] = data[i + 2] = tone;
    data[i + 3] = 255;
  }
  const texture = new DataTexture(data, size, size);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.magFilter = LinearFilter;
  texture.anisotropy = 4;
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
  // A tapered thenar pad wraps behind the weapon and meets the moving cuff.
  // It belongs to the hand so the thumb web stays closed as the wrist rolls.
  shell.loft(fabric, right, [
    [17, -18, 23, 9, 12], [14, -10, 29, 18, 24], [11, -8, 35, 22, 27],
    [12, -9, 40, 23, 28], [14, -14, 48, 23, 24], [18, -17, 55, 17, 20],
    [19, -18, 61, 7, 9],
  ], 24);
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
    const y = [28, 8, -12, -30.5][i], r = [10.4, 11.1, 10.5, 9.3][i];
    const f = [.97, 1.04, .99, .86][i];
    const angle = [5, 1, -1, -6][i];
    const trigger = !i && (shape === 'trigger' || shape === 'pull');
    const bend = shape === 'pull' ? 9 : 0;
    const curl = (shape === 'grip' ? 11 : 4) + [0, 4, 1, -6][i];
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
      [22, y + 1, -46 + bend * .5, r], [20, y, -53 + bend * .6, r * .94],
      [18, y, -57 + bend * .7, r * .93], [9, y, -60 + bend, r * .88],
      [4, y, -58 + bend, r * .82], [-3, y, -51 + bend, r * .79],
      [-5, y, -46 + bend, r * .72], [-6, y, -43 + bend, r * .42],
      [-6, y, -42 + bend, .6],
    );
    else path.push(
      [17, y, -30 * f, r], [12, y, -31 * f, r * .96], [4, y, -31 * f, r],
      [-13, y, -27 * f, r], [-20, y, -20 * f, r * .95],
      [-23, y - angle * .32, -8 * f + curl * .45, r * .95], [-22, y - angle * .37, 1 + curl, r * .89],
      [-20, y - angle * .44, 6 + curl, r * .61], [-18, y - angle * .5, 8 + curl, .85],
    );
    shell.loft(leather, up, path, 32, 'finger');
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
  ], 32, 'thumb');
  shell.loft(rubber, up, [
    [9, 15, 44, 1], [1, 21, 46, 7, 2], [-10, 26, 42, 8, 3],
    [-21, 30, 35, 7, 2], [-25, 31, 27, 1],
  ]);
  // Stitching and the overlapping leather at the thumb joint remain
  // visible from behind the sights.
  shell.loft(thread, up, [[9, 19, 43, .3], [0, 24, 47, .72], [-10, 29, 44, .72],
    [-20, 32, 37, .72], [-25, 32, 29, .3]], 6);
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
    [0, 0, -21, 10, 14], [0, 0, -13, 22, 27], [0, 0, -5, 30, 34],
    [0, 0, 3, 31, 35], [0, 0, 22, 32, 34], [0, 0, 54, 36, 37],
  ], 32, 'band');
  shell.loft(edge, right, [
    [0, 0, 1, 30, 34], [0, 0, 4, 33, 37], [0, 0, 25, 35, 37], [0, 0, 27, 33, 36],
  ], 32, 'band');
  shell.loft(fabric, right, [
    [0, 0, 7, 33, 37], [0, 0, 8, 34, 38], [0, 0, 20, 36, 38], [0, 0, 22, 35, 37],
  ], 32, 'band');
  // Raised fastener tab over the wrist.
  shell.loft(rubber, up, [[-24, 26, 13, 1], [-18, 34, 13, 3, 7], [-3, 38, 14, 4, 9],
    [14, 36, 15, 4, 9], [20, 32, 16, 3, 7], [23, 27, 16, 1]]);
  for (const x of [-10, -5, 0, 5, 10]) {
    const y = 42 - x * x * .017;
    shell.loft(fabric, right, [[x, y - 1, 9, .5], [x + 2, y, 14, 1.3], [x, y - 1, 19, .5]], 8);
  }
  return shell.geometry();
}

export function sleeveGeometry() {
  const shell = new Shell();
  const body: Section[] = [];
  // Folded cuffs, loose forearm and curved elbow panels. The elbow
  // sits 300 mm along +Z before the IK stretch is applied.
  const widths = [30, 32, 35, 39, 43, 46, 48, 47, 48, 46, 48, 52, 53, 53, 49,
    51, 55, 57, 56, 54, 52, 56, 58, 58, 55, 58, 60, 61, 59, 58, 56, 49, 26, 1];
  widths.forEach((w, i) => body.push([0, 0, 26 + i * 9.5, w, w * .98]));
  shell.loft(0xf4f4f4, right, body, 40, 'sleeve');
  shell.loft(0xf0f0f0, right, [
    [0, 0, 21, 33, 35], [0, 0, 24, 38, 40], [0, 0, 27, 41, 43],
    [0, 0, 32, 43, 44], [0, 0, 34, 42, 43], [0, 0, 36, 43, 44],
    [0, 0, 55, 47, 48], [0, 0, 57, 46, 47], [0, 0, 59, 47, 48],
    [0, 0, 64, 49, 50], [0, 0, 68, 47, 48], [0, 0, 69, 40, 41],
  ], 40, 'hem');
  return shell.geometry();
}
