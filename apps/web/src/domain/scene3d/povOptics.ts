import {
  BufferGeometry, Float32BufferAttribute, GLSL3, Mesh, OrthographicCamera,
  RawShaderMaterial, Scene, Vector2, type WebGLRenderer,
} from 'three';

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
uniform float blur;
uniform float whiteout;
in vec2 uv;
out vec4 color;
void main() {
  vec2 p = (uv * 2.0 - 1.0) * apertureScale;
  float r = length(p);
  float edge = max(fwidth(r), 0.00001);
  float aperture = 1.0 - smoothstep(0.925 - edge, 0.925 + edge, r);
  vec2 linePixel = max(fwidth(p), vec2(0.00001));
  vec2 line = 1.0 - smoothstep(linePixel * 0.38, linePixel * 1.25 + blur, abs(p));
  float crosshair = max(line.x, line.y) * mix(1.0, 0.55, smoothstep(0.0, 0.02, blur));
  float vignette = smoothstep(0.42, 0.925, r) * 0.32;
  float rim = smoothstep(0.855, 0.917, r) * aperture;
  float mask = max(crosshair, 1.0 - aperture * (1.0 - vignette));
  float scopeOpacity = scope * max(mask, rim * 0.45);
  vec3 lens = vec3(0.13, 0.21, 0.26) * rim * aperture * (1.0 - crosshair);
  float opacity = whiteout + scopeOpacity * (1.0 - whiteout);
  vec3 premultiplied = vec3(whiteout) + lens * scopeOpacity * (1.0 - whiteout);
  color = vec4(premultiplied / max(opacity, 0.00001), opacity);
}
`;

/** Blend over the tonemapped destination. The caller owns its render target and aperture/scissor. */
export class PovScreenOverlayPass {
  private readonly uniforms = {
    apertureScale: { value: new Vector2() }, scope: { value: 0 }, blur: { value: 0 }, whiteout: { value: 0 },
  };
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

  render(renderer: WebGLRenderer, width: number, height: number, state: PovScreenOverlay): void {
    const scope = state.hideViewModelWhenZoomed ? clamp(state.scopeAlpha, 0, 1) : 0;
    const whiteout = povFlashAlpha(state.flashRemaining, state.flashMaxAlpha);
    if (width <= 0 || height <= 0 || (scope === 0 && whiteout === 0)) return;
    const shortSide = Math.min(width, height);
    this.uniforms.apertureScale.value.set(width / shortSide, height / shortSide);
    this.uniforms.scope.value = scope;
    this.uniforms.blur.value = 0.018 * clamp(state.scopeInaccuracy + 0.55 * state.movement, 0, 1);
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
    this.geometry.dispose();
    this.material.dispose();
  }
}
