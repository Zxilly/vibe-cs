import { Camera, DirectionalLight, Group, HemisphereLight, Scene, PointLight, Vector3 } from 'three';
import type { SandboxFrame, SandboxTracer } from '../types/sandbox';
import type { MapTransform } from './coords';
import { Beacon, Fire, Grenade, Smoke, Tracer } from './effects';
import { ActorAssets, Operator } from './Operator';
import { ContactShadows } from './contactShadows';
import { ActorShadows } from './actorShadows';
import { disposeTree, radialTexture } from './resources';
import { floorAt, floorName, type MapFloor } from './floors';
import { arrangeLabels } from './labelLayout';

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
  readonly labels = document.createElement('div');
  private readonly tags: Operator['tag'][] = [];
  private readonly projected = new Vector3();
  private readonly assets = new ActorAssets();
  private readonly players = new Pool(this.root, Operator);
  private readonly contacts = new ContactShadows(radialTexture());
  private readonly shadows: ActorShadows;
  private readonly grenades = new Pool(this.root, Grenade);
  private readonly smokes = new Pool(this.root, Smoke);
  private readonly fires = new Pool(this.root, Fire);
  private readonly beams = new Pool(this.root, Tracer);
  private readonly bomb = new Beacon();
  private readonly glows: PointLight[] = [];
  private readonly tracers = new Map<string, { tracer: SandboxTracer; born: number; duration: number }>();
  private frame: SandboxFrame | null = null;
  private lastTransform?: MapTransform;
  private dirty = true;
  private showLabels = true;
  private showSightlines = true;
  private floors: MapFloor[] = [];
  private top = 0;
  private bottom = 0;
  private right = 0;
  private width = 0;
  private height = 0;

  constructor(key: DirectionalLight) {
    this.shadows = new ActorShadows(key);
    this.root.add(this.bomb, this.contacts);
    this.labels.style.cssText = 'position:absolute;inset:0;pointer-events:none;overflow:hidden';
  }

  get lightCount() { return this.root.visible ? this.glows.length : 0; }

  setVisibility(labels: boolean, sightlines: boolean) {
    this.showLabels = labels;
    this.showSightlines = sightlines;
    this.labels.hidden = !labels;
  }

  setFloors(floors: MapFloor[]) {
    this.floors = floors;
    // Tracers persist between decoder samples but must not leak across slices.
    this.tracers.clear();
  }

  pushFrame(frame: SandboxFrame | null) {
    const now = performance.now() / 1000;
    const last = this.frame;
    if (!frame || !last || frame.matchTimeSec < last.matchTimeSec - 0.5 || last.score.mapName !== frame.score.mapName) {
      this.tracers.clear();
    }
    if (frame) {
      for (const tracer of frame.tracers) {
        if (this.tracers.get(tracer.id)?.tracer.tick === tracer.tick) continue;
        // The decoder reports remaining TTL, not the original lifetime.
        const elapsed = (frame.tick - tracer.tick) / frame.tickRate;
        this.tracers.set(tracer.id, { tracer, born: now - elapsed, duration: tracer.ttlSec + elapsed });
      }
    }
    this.frame = frame;
    this.dirty = true;
  }

  update(now: number, transform: MapTransform, key: DirectionalLight, fill: HemisphereLight) {
    const frame = this.frame;
    this.root.visible = !!frame;
    if (!frame) {
      this.shadows.sync(key, this.players.items, 0, transform.scale, false);
      return;
    }
    const time = frame.matchTimeSec;
    let shadowChanged = this.lastTransform !== transform;
    let contactsDirty = this.dirty || this.lastTransform !== transform;
    for (const p of frame.players) {
      const floor = this.floors.length > 1 ? floorName(this.floors[floorAt(this.floors, p.position.z)]) : '';
      const actor = this.players.take();
      const usedModel = actor.usesModel;
      const changed = actor.updatePlayer(this.assets, p, transform, time,
        this.showLabels, this.showSightlines, floor, this.width < 600);
      shadowChanged ||= changed;
      contactsDirty ||= usedModel !== actor.usesModel;
    }
    this.players.finish();
    this.shadows.sync(key, this.players.items, frame.players.length, transform.scale, shadowChanged);
    if (contactsDirty) this.contacts.sync(frame.players, this.players.items, transform.scale, key.position);
    if (this.dirty || this.lastTransform !== transform) {
      for (const g of frame.grenades) this.grenades.take().sync(g, transform);
      this.grenades.finish();
      this.lastTransform = transform;
      this.dirty = false;
    }
    for (const smoke of frame.smokes) this.smokes.take().sync(smoke, transform, frame, key, fill);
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

  resize(width: number, height: number, top: number, bottom: number, right: number) {
    this.width = width;
    this.height = height;
    this.top = top;
    this.bottom = height - bottom;
    this.right = width - right;
  }

  renderLabels(camera: Camera, wide: boolean) {
    if (!this.showLabels) return;
    const { width, height, tags } = this;
    const tagWidth = width < 600 ? 94 : 120;
    tags.length = 0;
    // The scene pass has already updated every world matrix. Project each
    // anchor once and reuse that position to place both the marker and label.
    for (const player of this.players.items) {
      const tag = player.tag;
      if (!this.frame || !player.visible || !tag.visible) {
        tag.hide();
        continue;
      }
      const point = this.projected.setFromMatrixPosition(tag.matrixWorld).project(camera);
      if (Math.abs(point.x) > 1 || Math.abs(point.y) > 1 || Math.abs(point.z) > 1) {
        tag.hide();
        continue;
      }
      tag.anchorX = (1 + point.x) * width / 2;
      tag.anchorY = (1 - point.y) * height / 2;
      // In a director shot the torso can be dozens of pixels below the tag.
      // In the wide view the team marker is the entire exclusion area.
      if (!wide) point.setFromMatrixPosition(player.matrixWorld).project(camera);
      tag.footX = (1 + point.x) * width / 2;
      tag.footY = (1 - point.y) * height / 2;
      tags.push(tag);
    }
    arrangeLabels(tags, tagWidth, this.top, this.bottom, this.right);
    for (const tag of tags) tag.place(this.labels, tagWidth, wide);
  }

  dispose() {
    this.pushFrame(null);
    this.labels.remove();
    this.shadows.dispose();
    disposeTree(this.root, ...this.assets.release());
  }
}
