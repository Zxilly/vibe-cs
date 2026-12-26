import { MathUtils, PerspectiveCamera, Spherical, Vector3, type Box3, type Vector4 } from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import type { CameraPreset, SandboxPlayer } from '../types/sandbox';
import { MAP_WIDTH, type MapTransform } from './coords';
import { aimThroughEyes } from './playerPov';
import { overheadFit, type Viewport } from './overheadFit';
import { sandboxFit } from './sandboxFit';
import { SCREEN_CENTER, SCREEN_DEPTH, SCREEN_HEIGHT, SCREEN_WIDTH } from './CurvedStreamScreen';
import type { DirectorShot } from './DirectorTracker';

type Framing = 'balanced' | 'stream' | 'sandbox' | 'overhead';
const moveKeys = new Set(['KeyW', 'KeyA', 'KeyS', 'KeyD', 'KeyQ', 'KeyE']);
const halfPi = Math.PI / 2;

function typing(target: EventTarget | null) {
  return target instanceof HTMLElement && (target.isContentEditable || target.matches('input,textarea,select'));
}

function focusHeight(phi: number) {
  return MathUtils.smoothstep(phi, 0.68, 1.55) * SCREEN_CENTER.y;
}

export class CameraRig {
  readonly camera = new PerspectiveCamera(42, 1, 0.04, 180);
  // OrbitControls drives the requested pose. Damp the rendered pose separately so
  // wheel, touch, keyboard and presets all use the same time-based response.
  private readonly goal = this.camera.clone();
  private readonly controls: OrbitControls;
  private readonly focus = new Vector3();
  private readonly orbit = new Spherical();
  private readonly desired = new Spherical();
  private readonly delta = new Vector3();
  private readonly keys = new Set<string>();
  private readonly listeners = new AbortController();
  private framing: Framing | null = 'balanced';
  private free = false;
  private directing = false;
  private pov?: SandboxPlayer;
  private previousPhi = 0;
  private initialized = false;
  private viewport!: Viewport;
  private map?: MapTransform;
  private floorClip?: Vector4;
  private cutBounds?: Box3;

  get focusDistance() { return this.pov ? 0 : this.orbit.radius; }
  // From above, the glass reflects the map sun and the video wall clips
  // the skyline. Keep both in the low-angle studio and immersive views.
  get isLookingDown() { return !!this.pov || this.orbit.phi < 1; }
  get isOverhead() { return !this.pov && this.orbit.phi < 0.22; }

  setMapTransform(map: MapTransform, floorClip?: Vector4, cutBounds?: Box3) {
    const changedMap = this.map !== map || this.cutBounds !== cutBounds;
    if (!changedMap && this.floorClip === floorClip) return;
    this.map = map;
    this.floorClip = floorClip;
    this.cutBounds = cutBounds;
    if (this.framing === 'overhead' || (changedMap && this.framing === 'sandbox')) this.frame(this.framing);
  }

  constructor(private readonly canvas: HTMLCanvasElement, private readonly onManual: () => void) {
    const controls = this.controls = new OrbitControls(this.goal, canvas);
    controls.minDistance = 0.45;
    controls.maxDistance = 140;
    controls.rotateSpeed = 0.46;
    controls.zoomSpeed = 1.24;
    controls.minPolarAngle = 0.035;
    controls.maxPolarAngle = 1.68;
    controls.addEventListener('start', this.interrupt);
    const { signal } = this.listeners;
    window.addEventListener('keydown', this.keyDown, { signal });
    window.addEventListener('keyup', (event) => this.keys.delete(event.code), { signal });
    window.addEventListener('blur', () => this.keys.clear(), { signal });
    document.addEventListener('focusin', () => this.keys.clear(), { signal });
    canvas.addEventListener('dblclick', this.lock, { signal });
    document.addEventListener('mousemove', this.look, { signal });
    document.addEventListener('pointerlockchange', () => {
      controls.enableRotate = document.pointerLockElement !== canvas;
    }, { signal });
  }

  private interrupt = () => {
    if (this.directing || this.framing) this.onManual();
    this.framing = null;
  };

  private keyDown = (event: KeyboardEvent) => {
    if (this.pov || !this.free || event.ctrlKey || event.altKey || event.metaKey || typing(event.target)) return;
    if (moveKeys.has(event.code)) {
      this.interrupt();
      this.keys.add(event.code);
    }
  };

  private lock = async () => {
    if (this.pov || !this.canvas.requestPointerLock) return;
    try {
      await this.canvas.requestPointerLock();
      if (this.pov || this.listeners.signal.aborted) this.unlock();
    } catch { /* Embedded players may disallow pointer lock. Drag still works. */ }
  };

  private unlock() {
    if (document.pointerLockElement === this.canvas) document.exitPointerLock();
  }

  private look = (event: MouseEvent) => {
    if (this.pov || document.pointerLockElement !== this.canvas) return;
    this.interrupt();
    const target = this.controls.target;
    const aim = this.desired.setFromVector3(this.delta.subVectors(this.goal.position, target));
    aim.theta -= event.movementX * 0.002;
    aim.phi = MathUtils.clamp(aim.phi - event.movementY * 0.002, 0.035, Math.PI - 0.035);
    target.copy(this.goal.position).sub(this.delta.setFromSpherical(aim));
    this.previousPhi = aim.phi;
  };

  resize(viewport: Viewport) {
    this.viewport = viewport;
    const { width, height } = viewport;
    this.camera.aspect = this.goal.aspect = width / height;
    this.camera.updateProjectionMatrix();
    this.goal.updateProjectionMatrix();
    if (this.framing) this.frame(this.framing);
    if (!this.initialized) {
      this.focus.copy(this.controls.target);
      this.orbit.copy(this.desired);
      this.initialized = true;
    }
  }

  setCameraPreset(preset: CameraPreset) {
    this.free = preset === 'free';
    this.keys.clear();
    if (!this.free) this.unlock();
    this.controls.maxPolarAngle = this.free ? Math.PI - 0.035 : 1.68;
    if (preset === 'free') this.framing = null;
    else this.frame(preset);
  }

  resetCamera() {
    this.free = false;
    this.unlock();
    this.keys.clear();
    this.frame('balanced');
  }

  // Leave the orbit and its target intact. On exit, even a free camera
  // returns to its previous pose instead of flying out through the player.
  setPov(player?: SandboxPlayer) {
    if (!!this.pov !== !!player) {
      this.controls.enabled = !player;
      this.keys.clear();
      if (player) this.unlock();
      else {
        this.camera.fov = this.goal.fov;
        this.camera.near = this.goal.near;
        this.camera.updateProjectionMatrix();
        this.camera.position.setFromSpherical(this.orbit).add(this.focus);
        this.camera.lookAt(this.focus);
      }
    }
    this.pov = player;
  }

  setDirectorMode(enabled: boolean) {
    if (this.directing === enabled) return;
    this.directing = enabled;
    this.framing = null;
    this.free = true;
    this.keys.clear();
    this.unlock();
    this.controls.target.copy(this.focus);
    this.goal.position.copy(this.camera.position);
    this.previousPhi = this.orbit.phi;
    this.controls.update();
  }

  direct(shot: DirectorShot | undefined, transform: MapTransform) {
    if (!shot) {
      if (this.framing !== 'sandbox') this.frame('sandbox');
      return;
    }
    this.framing = null;
    const target = transform.source2ToSandbox(shot.position, this.controls.target);
    target.y += 36 * transform.scale;
    // Source yaw zero faces +X; the orbit vector points back toward the viewer.
    const theta = shot.yaw == null ? this.orbit.theta : MathUtils.degToRad(shot.yaw - 90);
    const radius = shot.distance * transform.scale / Math.min(1, this.camera.aspect);
    this.goal.position.setFromSphericalCoords(radius, MathUtils.degToRad(36), theta).add(target);
  }

  private frame(framing: Framing) {
    this.framing = framing;
    const target = this.controls.target;
    if (framing === 'sandbox') {
      const map = this.map;
      const bounds = this.cutBounds ?? (map && map.bounds.clone().applyMatrix4(map.mapMatrix));
      const size = bounds ? bounds.getSize(this.delta)
        : this.delta.set(MAP_WIDTH, MAP_WIDTH * 0.25, MAP_WIDTH);
      const pose = sandboxFit(this.viewport, size, this.goal.fov, !!this.cutBounds);
      target.copy(pose.target);
      if (this.cutBounds) target.y += this.cutBounds.min.y;
      this.previousPhi = pose.phi;
      this.desired.set(pose.radius, pose.phi, pose.yaw);
      this.goal.position.setFromSpherical(this.desired).add(target);
      this.controls.update();
      return;
    }
    if (framing === 'overhead') {
      // North up. Fit the actual map aspect, leaving room for controls on
      // portrait screens. Only reframe explicit selections. Auto tracking
      // and manually panned views keep their existing world coordinates.
      const map = this.map;
      const clip = this.floorClip;
      const span = map?.bounds.getSize(this.delta);
      const width = map && span ? (clip ? clip.z - clip.x : span.x) * map.scale : MAP_WIDTH;
      const depth = map && span ? (clip ? clip.w - clip.y : span.y) * map.scale : MAP_WIDTH;
      const height = map && span ? Math.min(2.5, span.z * map.scale * 0.5) : 1;
      const { half, offsetX, offsetZ } = overheadFit(this.viewport, width, depth);
      if (clip && map) {
        map.source2ToSandbox({ x: (clip.x + clip.z) / 2, y: (clip.y + clip.w) / 2, z: map.bounds.min.z }, target);
        target.y = height;
      } else target.set(0, height, 0);
      // Move the orbit target, so leaving the preset for a manual pan keeps
      // the same projection and never jumps back to the canvas center.
      target.x += offsetX;
      target.z += offsetZ;
      this.previousPhi = this.controls.minPolarAngle;
      this.desired.set(half / Math.tan(MathUtils.degToRad(this.goal.fov / 2)), this.previousPhi, 0);
      this.goal.position.setFromSpherical(this.desired).add(target);
      this.controls.update();
      return;
    }
    const stream = framing === 'stream';
    if (stream) target.copy(SCREEN_CENTER);
    else target.set(0, 4.65, 0);
    const phi = halfPi - MathUtils.degToRad(stream ? 0 : 18);
    const back = new Vector3().setFromSphericalCoords(1, phi, 0);
    const right = new Vector3().crossVectors(this.camera.up, back).normalize();
    const up = new Vector3().crossVectors(back, right);
    const tan = Math.tan(MathUtils.degToRad(this.goal.fov / 2));
    // Frame the playable center boldly, letting decorative outskirts extend under the floating dock.
    const extent = MAP_WIDTH * 0.42;
    let distance = 0;
    const fit = (x: number, y: number, z: number) => {
      const p = new Vector3(x, y, z).sub(target);
      const halfHeight = Math.max(Math.abs(p.dot(up)) / 0.88,
        Math.abs(p.dot(right)) / (0.92 * this.camera.aspect));
      distance = Math.max(distance, halfHeight / tan + p.dot(back));
    };
    for (const x of [-1, 1]) {
      for (const y of [-1, 1]) {
        fit(x * SCREEN_WIDTH / 2, SCREEN_CENTER.y + y * SCREEN_HEIGHT / 2, SCREEN_CENTER.z + SCREEN_DEPTH);
        if (!stream) fit(x * extent, 0, y * extent);
      }
    }
    this.previousPhi = phi;
    this.desired.set(distance, phi, 0);
    this.goal.position.setFromSpherical(this.desired).add(target);
    this.controls.update();
  }

  update(dt: number) {
    if (this.pov && this.map) return aimThroughEyes(this.camera, this.map, this.pov);
    const { target } = this.controls;
    const locked = document.pointerLockElement === this.canvas;
    this.controls.maxPolarAngle = this.free || locked ? Math.PI - 0.035 : 1.68;
    this.controls.update();
    const aim = this.desired.setFromVector3(this.delta.subVectors(this.goal.position, target));
    if (!this.free && !locked && aim.phi !== this.previousPhi) {
      // Lift the pivot as the viewer pitches up; a fixed orbit around the table
      // would keep the table centered even when looking toward the screen.
      const lift = focusHeight(aim.phi) - focusHeight(this.previousPhi);
      target.y += lift;
      this.goal.position.y += lift;
    }
    this.previousPhi = aim.phi;
    if (this.keys.size && !typing(document.activeElement)) {
      const axis = (a: string, b: string) => Number(this.keys.has(a)) - Number(this.keys.has(b));
      this.delta.set(axis('KeyD', 'KeyA'), 0, axis('KeyS', 'KeyW')).applyQuaternion(this.goal.quaternion);
      this.delta.y += axis('KeyE', 'KeyQ');
      this.delta.normalize().multiplyScalar(dt * Math.max(2, aim.radius * 0.55));
      target.add(this.delta);
      this.goal.position.add(this.delta);
    }
    const alpha = 1 - Math.exp(-dt * (this.directing ? 3.4 : this.framing ? 6 : 16));
    this.focus.lerp(target, alpha);
    const diff = aim.theta - this.orbit.theta;
    const turn = Math.atan2(Math.sin(diff), Math.cos(diff)) * alpha;
    this.orbit.theta += this.directing ? MathUtils.clamp(turn, -dt * 1.4, dt * 1.4) : turn;
    this.orbit.phi = MathUtils.lerp(this.orbit.phi, aim.phi, alpha);
    this.orbit.radius = MathUtils.lerp(this.orbit.radius, aim.radius, alpha);
    this.camera.position.setFromSpherical(this.orbit).add(this.focus);
    this.camera.lookAt(this.focus);
  }

  dispose() {
    this.unlock();
    this.listeners.abort();
    this.controls.removeEventListener('start', this.interrupt);
    this.controls.dispose();
  }
}
