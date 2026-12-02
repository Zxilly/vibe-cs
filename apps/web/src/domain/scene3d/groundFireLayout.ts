import type { FireFillerSnapshot, FireSnapshot } from '../../data/utilitySpriteBinary';
import type { GroundFireSurface } from './groundFireSurface';
import type { Point3 } from './sceneMath';
import { flameSeed, TAU } from './utilityParticles';

const RIM_SECTORS = 7;
const FILL_GRID_RADIUS = 2;

interface Anchor {
  position: Point3;
  seed: number;
  heading: number;
  radius: number;
}

interface Layout {
  edge: Anchor[];
  filler: Anchor[];
}

interface TemplatePoint {
  x: number;
  y: number;
  z: number;
  heading: number;
  radius: number;
}

interface Patch {
  edge: TemplatePoint[];
  filler: TemplatePoint[];
}

/** Source supplies one editor-space template for an entire fire. Remap samples
 * into the union of the recorded footprints, keeping separate floors and tracing
 * each parent onto the map. The live client control-point snapshots are absent. */
export class GroundFireLayout {
  private readonly patch: Patch;
  private readonly sites = new Map<string, Layout>();
  private readonly contacts = new Map<string, number | null>();
  private frames = new WeakMap<readonly Point3[], Layout>();
  private surface: GroundFireSurface | undefined;

  constructor(edge: FireSnapshot, filler: FireFillerSnapshot) {
    let minX = Infinity, minY = Infinity;
    let maxX = -Infinity, maxY = -Infinity;
    for (let i = 0; i < edge.count; i++) {
      const x = edge.positions[i * 3]!;
      const y = edge.positions[i * 3 + 1]!;
      minX = Math.min(minX, x);
      maxX = Math.max(maxX, x);
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y);
    }
    const cx = (minX + maxX) / 2, cy = (minY + maxY) / 2;
    const extent = Math.max(1, maxX - minX, maxY - minY) / 2;
    // The filler snapshot carries the radius of the area surrounding a fire point.
    const footprintRadius = filler.radii[0]!;
    const sample = (sheet: FireSnapshot, rim: boolean) => {
      const bins = new Map<number, { score: number; point: TemplatePoint }>();
      for (let i = 0; i < sheet.count; i++) {
        const x = (sheet.positions[i * 3]! - cx) / extent;
        const y = (sheet.positions[i * 3 + 1]! - cy) / extent;
        const angle = Math.atan2(y, x), length = Math.hypot(x, y);
        // One representative per angular sector or interior cell keeps overdraw
        // bounded as the 64 network sites open up. Select original particles.
        const gx = Math.max(-FILL_GRID_RADIUS, Math.min(FILL_GRID_RADIUS, Math.round(FILL_GRID_RADIUS * x)));
        const gy = Math.max(-FILL_GRID_RADIUS, Math.min(FILL_GRID_RADIUS, Math.round(FILL_GRID_RADIUS * y)));
        const key = rim ? Math.floor((angle + Math.PI) / TAU * RIM_SECTORS) % RIM_SECTORS : gx + (2 * FILL_GRID_RADIUS + 1) * gy;
        const score = rim ? -length : (FILL_GRID_RADIUS * x - gx) ** 2 + (FILL_GRID_RADIUS * y - gy) ** 2;
        const previous = bins.get(key);
        if (previous && previous.score <= score) continue;
        // The projected rim starts inside the footprint and emits a trail of its own.
        const reach = rim ? footprintRadius * 0.5 : sheet.radii[i]!;
        const scale = reach / Math.max(1, length);
        bins.set(key, { score, point: {
          x: scale * x, y: scale * y, z: sheet.positions[i * 3 + 2]!,
          heading: Math.atan2(sheet.normals[i * 3 + 1]!, sheet.normals[i * 3]!),
          radius: rim ? sheet.radii[i]! : filler.scratch[i]!,
        } });
      }
      return Array.from(bins.values(), ({ point }) => point);
    };
    this.patch = { edge: sample(edge, true), filler: sample(filler, false) };
  }

  setSurface(surface: GroundFireSurface | undefined): void {
    this.sites.clear();
    this.contacts.clear();
    this.frames = new WeakMap();
    this.surface = surface;
  }

  groundAt(origin: Point3, x: number, y: number): number | null {
    if (!this.surface) return origin[2];
    const key = `${origin},${x},${y}`;
    const cached = this.contacts.get(key);
    if (cached !== undefined) return cached;
    const floor = this.surface.land(origin, x, y);
    if (this.contacts.size >= 512) this.contacts.delete(this.contacts.keys().next().value!);
    this.contacts.set(key, floor);
    return floor;
  }

  at(flames: readonly Point3[]): Layout {
    const cached = this.frames.get(flames);
    if (cached) return cached;
    const result: Layout = { edge: [], filler: [] };
    for (let i = 0; i < flames.length; i++) {
      const origin = flames[i]!;
      const anchors = this.site(origin);
      for (const kind of ['edge', 'filler'] as const) {
        for (const anchor of anchors[kind]) {
          const [x, y, z] = anchor.position;
          const distance = (x - origin[0]) ** 2 + (y - origin[1]) ** 2;
          // Assign overlap to its nearest site. Equal distances go to the first.
          const hidden = flames.some(([nx, ny, nz], j) => {
            if (j === i || Math.abs(nz - origin[2]) > 1 || Math.abs(nz - z) > 20) return false;
            const other = (nx - x) ** 2 + (ny - y) ** 2;
            return other < distance || (other === distance && j < i);
          });
          if (!hidden) result[kind].push(anchor);
        }
      }
    }
    this.frames.set(flames, result);
    return result;
  }

  private site(origin: Point3): Layout {
    const key = origin.join(',');
    const cached = this.sites.get(key);
    if (cached) return cached;
    const angle = flameSeed(origin) * TAU, c = Math.cos(angle), s = Math.sin(angle);
    const project = (points: readonly TemplatePoint[]) => {
      const anchors: Anchor[] = [];
      for (const p of points) {
        const x = origin[0] + c * p.x - s * p.y, y = origin[1] + s * p.x + c * p.y;
        const floor = this.surface ? this.surface.land(origin, x, y) : origin[2];
        if (floor === null) continue;
        const position: Point3 = [x, y, floor + Math.max(0, p.z)];
        anchors.push({ position, seed: flameSeed(position), heading: p.heading + angle, radius: p.radius });
      }
      return anchors;
    };
    const layout = { edge: project(this.patch.edge), filler: project(this.patch.filler) };
    if (this.sites.size >= 512) this.sites.delete(this.sites.keys().next().value!);
    this.sites.set(key, layout);
    return layout;
  }
}
