import { Camera, DirectionalLight, Group, HemisphereLight, MathUtils, Scene, PointLight, Vector3 } from 'three';
import { CSS2DRenderer } from 'three/addons/renderers/CSS2DRenderer.js';
import type { SandboxFrame, SandboxPlayer, SandboxTracer } from '../types/sandbox';
import type { MapTransform } from './coords';
import { Beacon, Fire, Grenade, Smoke, Tracer } from './effects';
import { ActorAssets, Operator } from './Operator';
import { disposeTree } from './resources';

class Pool<T extends Group> {
  readonly items: T[] = [];
  private used = 0;

  constructor(private parent: Scene, private create: new () => T) {}

  take() {
    if (this.used === this.items.length) {
      const item = new this.create();
      this.parent.add(item);
      this.items.push(item);
    }
    const item = this.items[this.used++];
    item.visible = true;
    return item;
  }

  finish() {
    for (let i = this.used; i < this.items.length; i++) this.items[i].visible = false;
    this.used = 0;
  }
}

export class TacticalOverlay {
  readonly root = new Scene();
  readonly labels = new CSS2DRenderer();
  private readonly assets = new ActorAssets();
  private readonly players = new Pool(this.root, Operator);
  private readonly grenades = new Pool(this.root, Grenade);
  private readonly smokes = new Pool(this.root, Smoke);
  private readonly fires = new Pool(this.root, Fire);
  private readonly beams = new Pool(this.root, Tracer);
  private readonly bomb = new Beacon();
  private readonly glows: PointLight[] = [];
  private readonly previous = new Map<string, SandboxPlayer>();
  private readonly tracers = new Map<string, { tracer: SandboxTracer; born: number; duration: number }>();
  private frame: SandboxFrame | null = null;
  private received = 0;
  private interval = 0;
  private lastTransform?: MapTransform;
  private dirty = true;
  private showLabels = true;
  private showSightlines = true;
  private top = 0;
  private bottom = 0;

  constructor() {
    this.root.add(this.bomb);
    this.labels.domElement.style.cssText += ';position:absolute;inset:0;pointer-events:none';
  }

  setVisibility(labels: boolean, sightlines: boolean) {
    this.showLabels = labels;
    this.showSightlines = sightlines;
    this.labels.domElement.hidden = !labels;
  }

  pushFrame(frame: SandboxFrame | null) {
    const now = performance.now() / 1000;
    const last = this.frame;
    this.previous.clear();
    this.interval = frame && last ? (frame.tick - last.tick) / frame.tickRate : 0;
    if (!frame || !last || this.interval < 0 || this.interval > 0.25 || last.score.mapName !== frame.score.mapName) {
      this.tracers.clear();
      this.interval = 0;
    } else {
      for (const player of last.players) this.previous.set(player.id, player);
    }
    if (frame) {
      for (const tracer of frame.tracers) {
        if (this.tracers.get(tracer.id)?.tracer.tick === tracer.tick) continue;
        // The decoder reports remaining TTL, not the original lifetime.
        const elapsed = (frame.tick - tracer.tick) / frame.tickRate;
        this.tracers.set(tracer.id, { tracer, born: now - elapsed, duration: tracer.ttlSec + elapsed });
      }
    }
    this.received = now;
    this.frame = frame;
    this.dirty = true;
  }

  update(now: number, transform: MapTransform, key: DirectionalLight, fill: HemisphereLight) {
    const frame = this.frame;
    this.root.visible = !!frame;
    if (!frame) return;
    const t = this.interval > 0 ? MathUtils.clamp((now - this.received) / this.interval, 0, 1) : 1;
    const time = frame.matchTimeSec;
    for (const p of frame.players) {
      this.players.take().updatePlayer(this.assets, p, this.previous.get(p.id), t, transform, time,
        this.showLabels, this.showSightlines);
    }
    this.players.finish();
    if (this.dirty || this.lastTransform !== transform) {
      for (const g of frame.grenades) this.grenades.take().sync(g, transform);
      this.grenades.finish();
      this.lastTransform = transform;
      this.dirty = false;
    }
    for (const smoke of frame.smokes) this.smokes.take().sync(smoke, transform, time, key, fill);
    this.smokes.finish();
    let count = 0;
    for (const inferno of frame.infernos) {
      if (!inferno.positions.length) continue;
      if (count === this.glows.length) {
        const light = new PointLight(0xff650e);
        this.glows.push(light);
        this.root.add(light);
      }
      const glow = this.glows[count++];
      glow.position.setScalar(0);
      for (const position of inferno.positions) {
        const fire = this.fires.take();
        fire.sync(position, transform, time);
        glow.position.add(fire.position);
      }
      glow.position.divideScalar(inferno.positions.length);
      glow.position.y += 52 * transform.scale;
      glow.distance = 230 * transform.scale;
      glow.intensity = (70 * transform.scale) ** 2 * (1 + .22 * Math.sin(time * 25 + count));
    }
    this.fires.finish();
    for (let i = count; i < this.glows.length; i++) this.glows[i].intensity = 0;
    for (const [id, { tracer, born, duration }] of this.tracers) {
      const age = Math.max(now - born, (frame.tick - tracer.tick) / frame.tickRate);
      if (age >= duration) this.tracers.delete(id);
      else if (age >= 0) this.beams.take().sync(tracer, transform, age, duration);
    }
    this.beams.finish();
    this.bomb.sync(frame.bomb, transform, time, frame.tick, frame.tickRate);
  }

  resize(width: number, height: number, top: number, bottom: number) {
    this.labels.setSize(width, height);
    this.top = top;
    this.bottom = height - bottom;
  }

  renderLabels(camera: Camera) {
    if (!this.showLabels) return;
    const { width, height } = this.labels.getSize();
    const occupied: Vector3[] = [];
    const tagWidth = width < 600 ? 112 : 132;
    for (const player of this.players.items) {
      if (!this.frame || !player.visible || !player.tag.visible) continue;
      const point = player.tag.getWorldPosition(new Vector3()).project(camera);
      if (Math.abs(point.x) > 1 || Math.abs(point.y) > 1 || Math.abs(point.z) > 1) {
        player.tag.visible = false;
        continue;
      }
      const x = (1 + point.x) * width / 2, y = (1 - point.y) * height / 2;
      // Keep callouts close to their anchors, including in crowded spawn groups.
      player.tag.visible = false;
      rows: for (const dy of [-22, -57, 30, 65, -92]) {
        point.y = y + dy;
        if (point.y < this.top + 17 || point.y > this.bottom - 17) continue;
        for (const dx of [0, -0.55, 0.55, -1.05, 1.05]) {
          const inset = tagWidth / 2 + 2;
          point.x = MathUtils.clamp(x + dx * tagWidth, inset, width - inset);
          if (occupied.some((p) => Math.abs(p.x - point.x) < tagWidth + 3 && Math.abs(p.y - point.y) < 34)) continue;
          player.tag.place(tagWidth, x - point.x, y - point.y);
          player.tag.visible = true;
          occupied.push(point);
          break rows;
        }
      }
    }
    this.labels.render(this.root, camera);
  }

  dispose() {
    this.pushFrame(null);
    this.labels.domElement.remove();
    disposeTree(this.root, ...this.assets.release());
  }
}
