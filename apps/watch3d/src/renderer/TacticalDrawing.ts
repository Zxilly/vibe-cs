import { Matrix4, Vector3, type Camera } from 'three';
import type { SandboxFrame, SandboxPlayer, TeamSide, Vec3 } from '../types/sandbox';
import type { MapTransform } from './coords';
import type { FloorRange } from './floors';
import { RoundTracks, type Track } from './roundTracks';

const teams = { CT: '#68aaff', T: '#ffb64b' };
const edge = '#101622';
const tau = 2 * Math.PI;

/** All strokes live in CSS pixels, like the nameplates. Project the real XYZ
 * samples after Three has updated the camera, including airborne utility. */
export class TacticalDrawing {
  readonly canvas = document.createElement('canvas');
  readonly tracks = new RoundTracks();
  private readonly ctx = this.canvas.getContext('2d')!;
  private readonly view = new Matrix4();
  private readonly lastView = new Matrix4();
  private lastTime = NaN;
  private readonly point = new Vector3();
  private readonly targets: { id: string; x: number; y: number }[] = [];
  private halfWidth = 0;
  private halfHeight = 0;
  private transform!: MapTransform;

  constructor() {
    this.canvas.style.cssText = 'position:absolute;inset:0;width:100%;height:100%;pointer-events:none';
    this.canvas.hidden = true;
  }

  invalidate() {
    this.lastTime = NaN;
  }

  pick(x: number, y: number) {
    if (this.canvas.hidden) return null;
    let best = 14 ** 2, id: string | null = null;
    for (const target of this.targets) {
      const distance = (target.x - x) ** 2 + (target.y - y) ** 2;
      if (distance <= best) {
        id = target.id;
        best = distance;
      }
    }
    return id;
  }

  draw(camera: Camera, transform: MapTransform, frame: SandboxFrame, width: number, height: number,
    range: FloorRange, selected: string | null, trails: boolean, utility: boolean, aim: boolean) {
    const { ctx, canvas, tracks } = this;
    const ratio = Math.min(2, window.devicePixelRatio);
    if (width !== 2 * this.halfWidth || height !== 2 * this.halfHeight ||
        canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
      this.invalidate();
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
      ctx.lineCap = ctx.lineJoin = 'round';
    }
    // Paused interpolation can yield a fresh frame object on every paint.
    // Cache by clock, without freezing the overlay when orbiting or zooming.
    this.view.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    if (this.lastTime === frame.matchTimeSec && this.transform === transform && this.view.equals(this.lastView)) return;
    this.lastTime = frame.matchTimeSec;
    this.lastView.copy(this.view);
    this.transform = transform;
    this.halfWidth = width / 2;
    this.halfHeight = height / 2;
    this.targets.length = 0;
    ctx.clearRect(0, 0, width, height);
    if (trails) this.paths(tracks.movement, selected, false);
    if (utility) this.paths(tracks.throws, null, true);
    for (const g of frame.grenades) {
      if (g.detonated || !this.project(g.position)) continue;
      const { x, y } = this.point;
      this.circle(x, y, 2.7, g.throwerTeam ? teams[g.throwerTeam] : '#fff');
    }
    if (aim) for (const player of frame.players) {
      if (player.alive) this.aim(player, player.id === selected);
    }
    for (const [id, { position, team }] of tracks.deaths) {
      if (position.z < range.minZ || position.z >= range.maxZ) continue;
      this.marker(id, position, team, false, selected);
    }
    // The selected target always wins a stack, both visually and for picking.
    const focus = frame.players.find(p => p.id === selected && p.alive);
    for (const p of frame.players) {
      if (p.alive && p !== focus) this.marker(p.id, p.position, p.team, true, selected);
    }
    if (focus) this.marker(focus.id, focus.position, focus.team, true, selected);
  }

  private project(point: Vec3, lift = 0) {
    const p = this.transform.source2ToSandbox(point, this.point);
    p.y += lift * this.transform.scale;
    p.applyMatrix4(this.view);
    if (p.z < -1 || p.z > 1) return false;
    p.x = (1 + p.x) * this.halfWidth;
    p.y = (1 - p.y) * this.halfHeight;
    return true;
  }

  private stroke(color: string, width: number) {
    const { ctx } = this;
    ctx.strokeStyle = edge + '85';
    ctx.lineWidth = width + 1.6;
    ctx.stroke();
    ctx.strokeStyle = color;
    ctx.lineWidth = width;
    ctx.stroke();
  }

  private paths(paths: Track[], player: string | null, utility: boolean) {
    const { ctx, point } = this;
    for (const side of ['CT', 'T', undefined] as const) {
      ctx.beginPath();
      let touched = false;
      for (const path of paths) {
        if (path.team !== side || (player && path.id !== player)) continue;
        const { points, tip } = path;
        let connected = false;
        for (let i = 0; i <= points.length; i++) {
          const p = i === points.length ? tip : points[i];
          if (!this.project(p, utility ? 0 : 8)) {
            connected = false;
            continue;
          }
          if (connected) {
            ctx.lineTo(point.x, point.y);
            touched = true;
          } else ctx.moveTo(point.x, point.y);
          connected = true;
        }
      }
      if (!touched) continue;
      const color = side ? teams[side] : '#ffffff';
      this.stroke(player || utility ? color : color + 'ba', player ? 2.3 : utility ? 1.6 : 1.25);
    }
  }

  private aim(p: SandboxPlayer, selected: boolean) {
    const { point, ctx } = this;
    if (!this.project(p.position, 8)) return;
    const { x, y } = point;
    const yaw = p.yaw * Math.PI / 180, pitch = p.pitch * Math.PI / 180;
    const reach = p.isScoped ? 850 : 420;
    if (!this.project({
      x: p.position.x + Math.cos(yaw) * Math.cos(pitch) * reach,
      y: p.position.y + Math.sin(yaw) * Math.cos(pitch) * reach,
      z: p.position.z - Math.sin(pitch) * reach,
    }, 8)) return;
    const gradient = ctx.createLinearGradient(x, y, point.x, point.y);
    gradient.addColorStop(0, '#ffffff');
    gradient.addColorStop(1, '#ffffff00');
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.lineTo(point.x, point.y);
    ctx.strokeStyle = gradient;
    ctx.lineWidth = selected ? 2.2 : 1.4;
    ctx.stroke();
  }

  private circle(x: number, y: number, radius: number, color: string) {
    const { ctx } = this;
    ctx.beginPath();
    ctx.arc(x, y, radius, 0, tau);
    ctx.fillStyle = color;
    ctx.fill();
    this.stroke('#ffffffce', 1);
  }

  private marker(id: string, position: Vec3, team: TeamSide, alive: boolean, selected: string | null) {
    if (!this.project(position, 8)) return;
    const { x, y } = this.point;
    const { ctx } = this;
    this.targets.push({ id, x, y });
    if (id === selected) {
      ctx.beginPath();
      ctx.arc(x, y, 10, 0, tau);
      this.stroke('#ffffff', 2);
    }
    if (alive) this.circle(x, y, id === selected ? 5.8 : selected ? 3.6 : 4.8, teams[team]);
    else {
      ctx.beginPath();
      ctx.moveTo(x - 3, y - 3);
      ctx.lineTo(x + 3, y + 3);
      ctx.moveTo(x - 3, y + 3);
      ctx.lineTo(x + 3, y - 3);
      this.stroke(teams[team], 2);
    }
  }
}
