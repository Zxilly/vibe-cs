import {
  BufferGeometry, Float32BufferAttribute, GLSL3, Mesh, OrthographicCamera,
  RawShaderMaterial, Scene, Vector2, type Texture, type WebGLRenderer,
} from 'three';

import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import { createTexture } from './mapSceneTextures';
import { verticalFov } from './sceneMath';

export const POV_UNZOOMED_FOV = 90;

export interface PovWeaponOptics {
  readonly zoom1Fov: number;
  readonly zoom2Fov: number | null;
  /** Source VData zoom times indexed by destination zoom level (0, 1, 2). */
  readonly zoomTime: readonly [number, number, number];
  readonly hideViewModelWhenZoomed: boolean;
}

const sniperZoomTime = [0.05, 0.05, 0.05] as const;
const awp: PovWeaponOptics = { zoom1Fov: 40, zoom2Fov: 10, zoomTime: sniperZoomTime, hideViewModelWhenZoomed: true };
const sniper: PovWeaponOptics = { zoom1Fov: 40, zoom2Fov: 15, zoomTime: sniperZoomTime, hideViewModelWhenZoomed: true };
const ironsights: PovWeaponOptics = {
  zoom1Fov: 45, zoom2Fov: null, zoomTime: [0.06, 0.10, 0], hideViewModelWhenZoomed: false,
};

export const POV_WEAPON_ZOOM: Readonly<Partial<Record<number, PovWeaponOptics>>> = Object.freeze({
  8: ironsights, 9: awp, 11: sniper, 38: sniper, 39: ironsights, 40: sniper,
});

export function povZoomFov(item: number, level: number): number {
  const optics = POV_WEAPON_ZOOM[item];
  return (level === 1 ? optics?.zoom1Fov : level === 2 ? optics?.zoom2Fov : null) ?? POV_UNZOOMED_FOV;
}

/** Three.js vertical degrees from Source's horizontal 4:3 angle. */
export { verticalFov as povVerticalFov };

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export function solvePovEyeHeight(duck: number, duckViewOffset?: number | null): number {
  if (duckViewOffset != null && duckViewOffset >= 46 && duckViewOffset <= 64) return duckViewOffset;
  return 64 - 18 * clamp(Number.isFinite(duck) ? duck : 0, 0, 1);
}

export interface PovCameraAngles { yaw: number; pitch: number }

/** Supply the resolved residual punch in Source degrees, positive pitch down. */
export function solvePovCameraAngles(
  yaw: number, pitch: number, aimPunchPitch: number, aimPunchYaw: number,
  out: PovCameraAngles = { yaw: 0, pitch: 0 },
): PovCameraAngles {
  const punchedYaw = yaw + aimPunchYaw;
  out.yaw = ((punchedYaw + 180) % 360 + 360) % 360 - 180;
  out.pitch = clamp(pitch + aimPunchPitch, -89.9, 89.9);
  return out;
}

export interface ViewmodelBobAndSway {
  /** Local camera axes, right/up/back, in Source units. */
  x: number;
  y: number;
  z: number;
  /** Local rotations in degrees. */
  pitch: number;
  yaw: number;
  roll: number;
}

/** Evaluate from replay time and pose derivatives. Reuse out for the render loop. */
export function solveViewmodelBobAndSway(
  horizontalSpeed: number, verticalSpeed: number, airborne: boolean, duck: number,
  yawVelocity: number, pitchVelocity: number, sourceTimeSeconds: number,
  out: ViewmodelBobAndSway = { x: 0, y: 0, z: 0, pitch: 0, yaw: 0, roll: 0 },
): ViewmodelBobAndSway {
  const movement = clamp(horizontalSpeed / 250, 0, 1);
  const crouch = clamp(duck, 0, 1);
  const phase = Math.PI * 2 * 1.7 * sourceTimeSeconds;
  const stride = airborne ? 0 : movement * (1 - 0.55 * crouch);
  const turn = clamp(yawVelocity / 360, -1, 1);
  const look = clamp(pitchVelocity / 360, -1, 1);
  const air = airborne ? clamp(verticalSpeed / 260, -1, 1) : 0;
  out.x = 0.44 * stride * Math.sin(phase) - 0.62 * turn;
  out.y = 0.32 * stride * Math.cos(2 * phase) - 0.33 * look - 0.55 * air - 0.14 * crouch;
  out.z = 0.28 * stride * Math.sin(2 * phase);
  out.yaw = -1.8 * turn;
  out.pitch = 0.65 * stride * Math.sin(2 * phase) - 1.6 * look + 1.1 * air;
  out.roll = 0.85 * stride * Math.sin(phase) - 1.2 * turn;
  return out;
}

const flashFadeSeconds = 0.75;
const flashExponent = 4;
const flashNormalization = Math.expm1(flashExponent);

/** Hold at peak until the final interval, then fade to zero at the blind event's end. */
export function povFlashAlpha(flashRemaining: number, flashMaxAlpha: number): number {
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return 0;
  const remaining = clamp(flashRemaining / flashFadeSeconds, 0, 1);
  return clamp(flashMaxAlpha / 255, 0, 1) * Math.expm1(flashExponent * remaining) / flashNormalization;
}

export interface PovScreenOverlay {
  readonly hideViewModelWhenZoomed: boolean;
  readonly scopeAlpha: number;
  readonly flashRemaining: number;
  readonly flashMaxAlpha: number;
  /** Normalized weapon inaccuracy and player movement, respectively. */
  readonly scopeInaccuracy: number;
  readonly movement: number;
}

const fragmentShader = `
precision highp float;
uniform vec2 apertureScale;
uniform float scope;
uniform float lineWidth;
uniform float whiteout;
uniform sampler2D scopeCircle;
uniform sampler2D scopeLens;
uniform sampler2D scopeLineBlur;
in vec2 uv;
out vec4 color;
void main() {
  vec3 premultiplied = vec3(whiteout);
  float opacity = whiteout;
  if (scope > 0.0) {
    vec2 p = (vec2(uv.x, 1.0 - uv.y) - 0.5) * apertureScale;
    vec2 lensUv = clamp(p + 0.5, 0.0, 1.0);
    float mask = texture(scopeCircle, lensUv).a;
    vec4 lens = texture(scopeLens, lensUv);
    // The authored line runs vertically. Rotate the same image for the horizontal line.
    float vertical = texture(scopeLineBlur, vec2(p.x / lineWidth + 0.5, lensUv.y)).a;
    float horizontal = texture(scopeLineBlur, vec2(p.y / lineWidth + 0.5, lensUv.x)).a;
    float clear = (1.0 - mask) * (1.0 - max(vertical, horizontal));
    opacity += scope * (1.0 - clear * (1.0 - lens.a)) * (1.0 - whiteout);
    premultiplied += scope * lens.rgb * lens.a * clear * (1.0 - whiteout);
  }
  color = vec4(premultiplied / max(opacity, 0.00001), opacity);
}
`;

/** Blend over the tonemapped destination. The caller owns its render target and aperture/scissor. */
export class PovScreenOverlayPass {
  private readonly uniforms = {
    apertureScale: { value: new Vector2() }, scope: { value: 0 }, lineWidth: { value: 0 }, whiteout: { value: 0 },
    scopeCircle: { value: null as Texture | null },
    scopeLens: { value: null as Texture | null },
    scopeLineBlur: { value: null as Texture | null },
  };
  private sprites: NativeUtilitySpriteBundle | null = null;
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly material = new RawShaderMaterial({
    glslVersion: GLSL3, uniforms: this.uniforms,
    vertexShader: `precision highp float; in vec3 position; out vec2 uv;
      void main() { uv = 0.5 * (position.xy + 1.0); gl_Position = vec4(position, 1.0); }`,
    fragmentShader, transparent: true, depthTest: false, depthWrite: false, toneMapped: false,
  });
  private readonly camera = new OrthographicCamera();
  private readonly scene = new Scene();

  constructor() {
    const triangle = new Mesh(this.geometry, this.material);
    triangle.frustumCulled = false;
    this.scene.add(triangle);
  }

  setNativeSprites(sprites: NativeUtilitySpriteBundle | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    for (const key of ['scopeCircle', 'scopeLens', 'scopeLineBlur'] as const) {
      const uniform = this.uniforms[key];
      uniform.value?.dispose();
      // This pass composites over the already tonemapped output.
      uniform.value = sprites === null ? null : createTexture(sprites.native.textures[key], false, 'clamp');
    }
  }

  render(renderer: WebGLRenderer, width: number, height: number, state: PovScreenOverlay): void {
    const scope = this.sprites !== null && state.hideViewModelWhenZoomed ? clamp(state.scopeAlpha, 0, 1) : 0;
    const whiteout = povFlashAlpha(state.flashRemaining, state.flashMaxAlpha);
    if (width <= 0 || height <= 0 || (scope === 0 && whiteout === 0)) return;
    const shortSide = Math.min(width, height);
    // At 1728 × 972, the authored circle's alpha falloff leaves 764 visible pixels.
    const lensSize = (790 / 972) * shortSide;
    this.uniforms.apertureScale.value.set(width / lensSize, height / lensSize);
    this.uniforms.scope.value = scope;
    this.uniforms.lineWidth.value = 4 / shortSide + 0.07 * clamp(state.scopeInaccuracy + 0.55 * state.movement, 0, 1);
    this.uniforms.whiteout.value = whiteout;
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      renderer.render(this.scene, this.camera);
    } finally {
      renderer.autoClear = autoClear;
    }
  }

  dispose(): void {
    this.setNativeSprites(null);
    this.geometry.dispose();
    this.material.dispose();
  }
}
