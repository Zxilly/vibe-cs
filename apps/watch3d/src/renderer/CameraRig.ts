import { MathUtils, PerspectiveCamera, Spherical, Vector3 } from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import type { CameraPreset } from '../types/sandbox';
import { TABLE_WIDTH } from './coords';
import { SCREEN_CENTER, SCREEN_HEIGHT, SCREEN_WIDTH } from './CurvedStreamScreen';

type Framing = 'balanced' | 'stream' | 'sandbox';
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
  private previousPhi = 0;
  private initialized = false;
  private verticalFit = 0.86;

  get focusDistance() { return this.orbit.radius; }

  constructor(private readonly canvas: HTMLCanvasElement) {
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

  private interrupt = () => { this.framing = null; };

  private keyDown = (event: KeyboardEvent) => {
    if (!this.free || event.ctrlKey || event.altKey || event.metaKey || typing(event.target)) return;
    if (moveKeys.has(event.code)) {
      this.interrupt();
      this.keys.add(event.code);
    }
  };

  private lock = async () => {
    if (!this.canvas.requestPointerLock) return;
    try {
      await this.canvas.requestPointerLock();
      if (this.listeners.signal.aborted) this.unlock();
    } catch { /* Embedded players may disallow pointer lock. Drag still works. */ }
  };

  private unlock() {
    if (document.pointerLockElement === this.canvas) document.exitPointerLock();
  }

  private look = (event: MouseEvent) => {
    if (document.pointerLockElement !== this.canvas) return;
    this.interrupt();
    const target = this.controls.target;
    const aim = this.desired.setFromVector3(this.delta.subVectors(this.goal.position, target));
    aim.theta -= event.movementX * 0.002;
    aim.phi = MathUtils.clamp(aim.phi - event.movementY * 0.002, 0.035, Math.PI - 0.035);
    target.copy(this.goal.position).sub(this.delta.setFromSpherical(aim));
    this.previousPhi = aim.phi;
  };

  resize(width: number, height: number, top: number, bottom: number) {
    this.verticalFit = MathUtils.clamp(0.94 * (height - top - bottom) / height, 0.32, 0.88);
    this.camera.aspect = this.goal.aspect = width / height;
    this.camera.setViewOffset(width, height, 0, (bottom - top) / 2, width, height);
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
    if (preset !== 'free') this.frame(preset);
  }

  resetCamera() {
    this.unlock();
    this.keys.clear();
    this.frame('balanced');
  }

  private frame(framing: Framing) {
    this.framing = framing;
    const target = this.controls.target;
    const stream = framing === 'stream', table = framing === 'sandbox';
    if (stream) target.copy(SCREEN_CENTER);
    else target.set(0, table ? 0 : 3.65, 0);
    const phi = halfPi - MathUtils.degToRad(stream ? 0 : table ? 56 : 14);
    const yaw = table ? 0.19 : 0;
    const back = new Vector3().setFromSphericalCoords(1, phi, yaw);
    const right = new Vector3().crossVectors(this.camera.up, back).normalize();
    const up = new Vector3().crossVectors(back, right);
    const tan = Math.tan(MathUtils.degToRad(this.camera.fov / 2));
    // Project the extremes of both layers, allowing space for the overlaid dock.
    let distance = 0;
    const fit = (x: number, y: number, z: number) => {
      const p = new Vector3(x, y, z).sub(target);
      const halfHeight = Math.max(Math.abs(p.dot(up)) / this.verticalFit,
        Math.abs(p.dot(right)) / (0.92 * this.camera.aspect));
      distance = Math.max(distance, halfHeight / tan + p.dot(back));
    };
    for (const x of [-1, 1]) {
      for (const y of [-1, 1]) {
        if (!table) fit(x * SCREEN_WIDTH / 2, SCREEN_CENTER.y + y * SCREEN_HEIGHT / 2, SCREEN_CENTER.z + 1.2);
        if (!stream) fit(x * TABLE_WIDTH / 2, -0.54, y * TABLE_WIDTH / 2);
      }
    }
    this.previousPhi = phi;
    this.desired.set(distance, phi, yaw);
    this.goal.position.setFromSpherical(this.desired).add(target);
    this.controls.update();
  }

  update(dt: number) {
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
    const alpha = 1 - Math.exp(-dt * (this.framing ? 6 : 16));
    this.focus.lerp(target, alpha);
    const diff = aim.theta - this.orbit.theta;
    this.orbit.theta += Math.atan2(Math.sin(diff), Math.cos(diff)) * alpha;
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
