import type { FireFillerSnapshot, FireSnapshot } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
import type { FireClimbContact, GroundFireSurface } from './groundFireSurface';
import type { Point3 } from './sceneMath';
import { flameSeed, TAU } from './utilityParticles';

const GROUND_FIRE_LAYOUT_CONFIG = {
  rimSectors: 7,
  fillGridRadius: 2,
  receiverTileSize: 12,
  receiverReach: 36,
  receiverFloorTolerance: 1,
  receiverLiftZ: 1.5,
  climbSpacing: 8,
  climbRays: 24,
  climbNormalDotMin: 0.8,
  climbReachScale: 0.8,
  ribbonReach: 60,
  ribbonStep: 15,
  incendiaryCenterSpread: 0.3,
  incendiaryRimScale: 1.1,
  ignitionTraceStepSeconds: 1 / 8,
  overlapTolerance: {
    incendiaryEdge: 8,
    default: 1,
  },
  overlapMaxZDelta: 20,
  cacheLimits: {
    contacts: 512,
    ignitionContacts: 384,
    climbSites: 512,
    receiverFrames: 128,
    receiverSites: 512,
    sites: 512,
  },
} as const;

export const FIRE_RECEIVER_TILE = GROUND_FIRE_LAYOUT_CONFIG.receiverTileSize;
const CLIMB_DIRECTIONS = Array.from({ length: GROUND_FIRE_LAYOUT_CONFIG.climbRays }, (_, i) => {
  const angle = i / GROUND_FIRE_LAYOUT_CONFIG.climbRays * TAU;
  return [Math.cos(angle), Math.sin(angle)] as const;
});

const ANCHOR_PROJECTION = {
  surface: 'surface',
  replay: 'replay',
  incendiary: 'incendiary',
} as const;

type AnchorProjection = (typeof ANCHOR_PROJECTION)[keyof typeof ANCHOR_PROJECTION];

const ANCHOR_KINDS = ['edge', 'filler'] as const;

export type ReceiverWeights = readonly [number, number, number, number];
interface ReceiverTile {
  position: Point3;
  weights: [number, number, number, number];
}

interface Anchor {
  position: Point3;
  site: string;
  seed: number;
  heading: number;
  radius: number;
}

interface Layout {
  edge: Anchor[];
  filler: Anchor[];
}

interface IgnitionContact {
  readonly stepStart: number;
  readonly time: number;
  readonly from: Point3;
  readonly point: Point3;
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

/** The first recorded presence of each burning site, independent of seek order. */
export function molotovSiteBirths(frames: readonly ReplayFrameRecord[], record: ReplayProjectileRecord): ReadonlyMap<string, number> {
  const starts = new Map<string, number>();
  const first = Math.max(0, frameIndexAtTick(frames, record.start_tick));
  let active = false;
  for (let i = first; i < frames.length; i++) {
    const { tick, projectiles } = frames[i]!;
    const fire = projectiles.find((entry) => entry.id === record.id && entry.active);
    if (!fire) {
      if (active || tick >= record.end_tick) break;
      continue;
    }
    // Edited replay windows can start with a fire that is already burning.
    const birth = i === 0 ? record.start_tick : tick;
    for (const site of fire.flames) {
      const key = site.join(',');
      if (!starts.has(key)) starts.set(key, birth);
    }
    active = true;
  }
  return starts;
}

/** Source supplies one editor-space template for an entire fire. Remap samples
 * into the union of the recorded footprints, keeping separate floors and tracing
 * each parent onto the map. The live client control-point snapshots are absent. */
export class GroundFireLayout {
  private readonly patch: Patch;
  private readonly footprintRadius: number;
  private readonly sites = new Map<string, Layout>();
  private readonly contacts = new Map<string, number | null>();
  private ribbonPaths = new WeakMap<{ position: Point3; heading: number }, { reach: number; floor: number }>();
  private readonly ignitionContacts = new Map<string, IgnitionContact | null>();
  private readonly climbSites = new Map<string, readonly FireClimbContact[]>();
  private climbFrames = new WeakMap<readonly Point3[], readonly FireClimbContact[]>();
  private readonly receiverSites = new Map<string, ReceiverTile[]>();
  private readonly receiverFrames = new Map<string, readonly ReceiverTile[]>();
  private frames = new WeakMap<readonly Point3[], { layout: Layout; projection: AnchorProjection }>();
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
    this.footprintRadius = footprintRadius;
    const sample = (sheet: FireSnapshot, rim: boolean) => {
      const bins = new Map<number, { score: number; point: TemplatePoint }>();
      for (let i = 0; i < sheet.count; i++) {
        const x = (sheet.positions[i * 3]! - cx) / extent;
        const y = (sheet.positions[i * 3 + 1]! - cy) / extent;
        const angle = Math.atan2(y, x), length = Math.hypot(x, y);
        const { fillGridRadius, rimSectors } = GROUND_FIRE_LAYOUT_CONFIG;
        // One representative per angular sector or interior cell keeps overdraw
        // bounded as the 64 network sites open up. Select original particles.
        const gx = Math.max(-fillGridRadius, Math.min(fillGridRadius, Math.round(fillGridRadius * x)));
        const gy = Math.max(-fillGridRadius, Math.min(fillGridRadius, Math.round(fillGridRadius * y)));
        const key = rim ? Math.floor((angle + Math.PI) / TAU * rimSectors) % rimSectors : gx + (2 * fillGridRadius + 1) * gy;
        const score = rim ? -length : (fillGridRadius * x - gx) ** 2 + (fillGridRadius * y - gy) ** 2;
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
    this.ribbonPaths = new WeakMap();
    this.ignitionContacts.clear();
    this.climbSites.clear();
    this.climbFrames = new WeakMap();
    this.receiverSites.clear();
    this.receiverFrames.clear();
    this.frames = new WeakMap();
    this.surface = surface;
  }

  groundAt(origin: Point3, x: number, y: number): number | null {
    if (!this.surface) return origin[2];
    const key = `${origin.join(',')},${x},${y}`;
    const cached = this.contacts.get(key);
    if (cached !== undefined) return cached;
    const floor = this.surface.land(origin, x, y);
    if (this.contacts.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.contacts) this.contacts.delete(this.contacts.keys().next().value!);
    this.contacts.set(key, floor);
    return floor;
  }

  /** Extend the center sheet around the inferno origin on the same local surface. */
  incendiaryCenterAt(point: Point3, origin: Point3): Point3 {
    if (!this.surface) return point;
    const spread = GROUND_FIRE_LAYOUT_CONFIG.incendiaryCenterSpread;
    const x = point[0] + spread * (point[0] - origin[0]);
    const y = point[1] + spread * (point[1] - origin[1]);
    const floor = this.groundAt(point, x, y);
    return floor === null ? point : [x, y, floor];
  }

  /** Keep the valid part of an inward ribbon path when its far end is blocked. */
  incendiaryRibbonPath(anchor: { position: Point3; heading: number }): { reach: number; floor: number } {
    const cached = this.ribbonPaths.get(anchor);
    if (cached) return cached;
    const { position, heading } = anchor;
    const [x, y, z] = position;
    const dx = Math.cos(heading), dy = Math.sin(heading);
    let reach = 0, floor = z;
    const { ribbonStep, ribbonReach } = GROUND_FIRE_LAYOUT_CONFIG;
    for (let step = ribbonStep; step <= ribbonReach; step += ribbonStep) {
      const land = this.surface ? this.surface.land(position, x - step * dx, y - step * dy) : z;
      if (land === null) break;
      reach = step;
      floor = land;
    }
    const path = { reach, floor };
    this.ribbonPaths.set(anchor, path);
    return path;
  }

  ignitionPosition(key: string, duration: number, age: number, positionAt: (seconds: number) => Point3): Point3 {
    if (!this.surface) return positionAt(age);
    let contact = this.ignitionContacts.get(key);
    if (contact === undefined) {
      contact = null;
      let from = positionAt(0);
      // Sample the curved path once per card. Retain the exact traced contact
      // point so the analytic motion curve cannot round through a wall.
      const step = GROUND_FIRE_LAYOUT_CONFIG.ignitionTraceStepSeconds;
      for (let elapsed = 0; elapsed < duration; elapsed += step) {
        const end = Math.min(duration, elapsed + step);
        const to = positionAt(end);
        const fraction = this.surface.trace(from, to);
        if (fraction !== null) {
          contact = { stepStart: elapsed, time: elapsed + (end - elapsed) * fraction, from,
            point: [from[0] + (to[0] - from[0]) * fraction, from[1] + (to[1] - from[1]) * fraction,
              from[2] + (to[2] - from[2]) * fraction] };
          break;
        }
        from = to;
      }
      if (this.ignitionContacts.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.ignitionContacts) {
        this.ignitionContacts.delete(this.ignitionContacts.keys().next().value!);
      }
      this.ignitionContacts.set(key, contact);
    }
    if (!contact || age < contact.stepStart) return positionAt(age);
    if (age >= contact.time) return contact.point;
    const { from, point } = contact;
    const t = (age - contact.stepStart) / (contact.time - contact.stepStart);
    return [from[0] + (point[0] - from[0]) * t, from[1] + (point[1] - from[1]) * t,
      from[2] + (point[2] - from[2]) * t];
  }

  at(flames: readonly Point3[], projection: AnchorProjection = ANCHOR_PROJECTION.surface): Layout {
    const cached = this.frames.get(flames);
    if (cached?.projection === projection) return cached.layout;
    const result: Layout = { edge: [], filler: [] };
    const { overlapTolerance, overlapMaxZDelta } = GROUND_FIRE_LAYOUT_CONFIG;
    for (let i = 0; i < flames.length; i++) {
      const origin = flames[i]!;
      const anchors = this.site(origin, projection);
      for (const kind of ANCHOR_KINDS) {
        const tolerance = projection === ANCHOR_PROJECTION.incendiary && kind === 'edge'
          ? overlapTolerance.incendiaryEdge
          : overlapTolerance.default;
        for (const anchor of anchors[kind]) {
          const [x, y, z] = anchor.position;
          const distance = (x - origin[0]) ** 2 + (y - origin[1]) ** 2;
          // Assign overlap to its nearest site. Equal distances go to the first.
          const hidden = flames.some(([nx, ny, nz], j) => {
            if (j === i || Math.abs(nz - origin[2]) > tolerance || Math.abs(nz - z) > overlapMaxZDelta) return false;
            const other = (nx - x) ** 2 + (ny - y) ** 2;
            return other < distance || (other === distance && j < i);
          });
          if (!hidden) result[kind].push(anchor);
        }
      }
    }
    this.frames.set(flames, { layout: result, projection });
    return result;
  }

  climbingAt(flames: readonly Point3[]): readonly FireClimbContact[] {
    const cached = this.climbFrames.get(flames);
    if (cached) return cached;
    const contacts: FireClimbContact[] = [];
    const { climbSpacing, climbNormalDotMin } = GROUND_FIRE_LAYOUT_CONFIG;
    for (const site of flames) {
      for (const contact of this.climbingSite(site)) {
        const [x, y, z] = contact.position;
        const [nx, ny] = contact.normal;
        if (contacts.some(({ position: [px, py, pz], normal: [qx, qy] }) =>
          (x - px) ** 2 + (y - py) ** 2 + (z - pz) ** 2 < climbSpacing ** 2 && nx * qx + ny * qy > climbNormalDotMin)) continue;
        contacts.push(contact);
      }
    }
    this.climbFrames.set(flames, contacts);
    return contacts;
  }

  private climbingSite(origin: Point3): readonly FireClimbContact[] {
    const key = origin.join(',');
    const cached = this.climbSites.get(key);
    if (cached) return cached;
    const contacts: FireClimbContact[] = [];
    const floor = this.surface?.land(origin, origin[0], origin[1]);
    if (this.surface && floor != null) {
      const from: Point3 = [origin[0], origin[1], floor];
      const reach = this.footprintRadius * GROUND_FIRE_LAYOUT_CONFIG.climbReachScale;
      for (const [dx, dy] of CLIMB_DIRECTIONS) {
        const contact = this.surface.climbContact(from, from[0] + reach * dx, from[1] + reach * dy);
        if (contact) contacts.push(contact);
      }
    }
    if (this.climbSites.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.climbSites) {
      this.climbSites.delete(this.climbSites.keys().next().value!);
    }
    this.climbSites.set(key, contacts);
    return contacts;
  }

  receiversAt(flames: readonly Point3[]): readonly ReceiverTile[] {
    // Decoded frames can carry different arrays for the same footprint.
    const footprint = flames.join(';');
    const cached = this.receiverFrames.get(footprint);
    if (cached) return cached;
    const tiles = new Map<string, ReceiverTile>();
    for (const flame of flames) {
      for (const tile of this.receiverSite(flame)) {
        const key = tile.position.join(',');
        const previous = tiles.get(key);
        if (previous) {
          for (let i = 0; i < 4; i++) {
            previous.weights[i] = 1 - (1 - previous.weights[i]!) * (1 - tile.weights[i]!);
          }
        } else {
          tiles.set(key, { position: tile.position, weights: [...tile.weights] });
        }
      }
    }
    const result = Array.from(tiles.values());
    if (this.receiverFrames.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.receiverFrames) {
      this.receiverFrames.delete(this.receiverFrames.keys().next().value!);
    }
    this.receiverFrames.set(footprint, result);
    return result;
  }

  private receiverSite(origin: Point3): readonly ReceiverTile[] {
    const key = origin.join(',');
    const cached = this.receiverSites.get(key);
    if (cached) return cached;
    const tiles: ReceiverTile[] = [];
    const floor = this.surface ? this.surface.land(origin, origin[0], origin[1]) : origin[2];
    if (floor !== null) {
      const { receiverReach, receiverFloorTolerance, receiverLiftZ } = GROUND_FIRE_LAYOUT_CONFIG;
      const [x, y] = origin;
      const contact: Point3 = [x, y, floor];
      const accepts = (sx: number, sy: number) => {
        const z = this.surface ? this.surface.land(contact, sx, sy) : floor;
        return z !== null && Math.abs(z - floor) < receiverFloorTolerance;
      };
      const weights = new Map<string, number>();
      const atCorner = (sx: number, sy: number) => {
        const cornerKey = `${sx},${sy}`;
        const cachedWeight = weights.get(cornerKey);
        if (cachedWeight !== undefined) return cachedWeight;
        const distance = Math.hypot(sx - x, sy - y);
        const weight = distance < receiverReach && accepts(sx, sy) ? (1 - distance / receiverReach) ** 2 : 0;
        weights.set(cornerKey, weight);
        return weight;
      };
      const size = FIRE_RECEIVER_TILE;
      for (let sx = Math.floor((x - receiverReach) / size) * size; sx < x + receiverReach; sx += size) {
        for (let sy = Math.floor((y - receiverReach) / size) * size; sy < y + receiverReach; sy += size) {
          const values = [atCorner(sx, sy), atCorner(sx + size, sy),
            atCorner(sx, sy + size), atCorner(sx + size, sy + size)] satisfies ReceiverTile['weights'];
          if (values.some((weight) => weight > 0) && accepts(sx + size / 2, sy + size / 2)) {
            tiles.push({ position: [sx + size / 2, sy + size / 2, Math.round(floor) + receiverLiftZ], weights: values });
          }
        }
      }
    }
    if (this.receiverSites.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.receiverSites) {
      this.receiverSites.delete(this.receiverSites.keys().next().value!);
    }
    this.receiverSites.set(key, tiles);
    return tiles;
  }

  private site(origin: Point3, projection: AnchorProjection): Layout {
    const key = origin.join(',');
    const cacheKey = `${projection}:${key}`;
    const cached = this.sites.get(cacheKey);
    if (cached) return cached;
    const angle = flameSeed(origin) * TAU, c = Math.cos(angle), s = Math.sin(angle);
    const project = (points: readonly TemplatePoint[], rim: boolean) => {
      const anchors: Anchor[] = [];
      for (const p of points) {
        const dx = c * p.x - s * p.y, dy = s * p.x + c * p.y;
        const scale = rim && projection === ANCHOR_PROJECTION.incendiary ? GROUND_FIRE_LAYOUT_CONFIG.incendiaryRimScale : 1;
        const x = origin[0] + scale * dx, y = origin[1] + scale * dy;
        const floor = this.surface ? this.surface.land(origin, x, y) : origin[2];
        if (floor === null) continue;
        // Keep the recorded Source contact as the lower bound of Molotov
        // particle placement after tracing the offset against the render mesh.
        const base = projection === ANCHOR_PROJECTION.replay ? Math.max(floor, origin[2]) : floor;
        const position: Point3 = [x, y, base + Math.max(0, p.z)];
        // A wider rim keeps the template's emission phase.
        const seedPosition: Point3 = [origin[0] + dx, origin[1] + dy, position[2]];
        anchors.push({ position, site: key, seed: flameSeed(seedPosition), heading: p.heading + angle, radius: p.radius });
      }
      return anchors;
    };
    const layout = { edge: project(this.patch.edge, true), filler: project(this.patch.filler, false) };
    if (this.sites.size >= GROUND_FIRE_LAYOUT_CONFIG.cacheLimits.sites) {
      this.sites.delete(this.sites.keys().next().value!);
    }
    this.sites.set(cacheKey, layout);
    return layout;
  }
}
