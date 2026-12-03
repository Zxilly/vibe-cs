import {
  BufferGeometry, Float32BufferAttribute, GLSL3, Mesh, OrthographicCamera,
  RawShaderMaterial, Scene, Vector2, Vector3, type Texture, type WebGLRenderer,
} from 'three';

import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { PlayerMaterialOpacity } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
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

export interface PovZoomTransition {
  readonly fromLevel: number;
  /** Seconds since the zoom change on the replay timeline. */
  readonly elapsedSeconds: number;
}

function zoomProgress(item: number, level: number, elapsedSeconds: number): number {
  const duration = POV_WEAPON_ZOOM[item]?.zoomTime[level] ?? 0;
  return duration > 0 ? smoothstep(clamp(elapsedSeconds / duration, 0, 1)) : 1;
}

/** Replay value of the viewmodel's Source 2 $ent_ironsight render attribute. */
export function povIronsight(
  frames: readonly ReplayFrameRecord[], player: ReplayPlayerRecord, tick: number, tickRate: number,
): number {
  const item = player.weapon_item;
  if (item === null || POV_WEAPON_ZOOM[item]?.hideViewModelWhenZoomed !== false) return 0;
  const zoomed = (entry: ReplayPlayerRecord) =>
    (entry.motion?.zoom_level ?? 0) > 0 || entry.motion?.scoped === true;
  const target = Number(zoomed(player));
  const durationTicks = POV_WEAPON_ZOOM[item].zoomTime[target]! * tickRate;
  for (let index = frameIndexAtTick(frames, tick); index > 0; index--) {
    const change = frames[index]!.tick;
    const previous = frames[index - 1]!;
    if (tick - change >= durationTicks || change - previous.tick > durationTicks) break;
    const before = previous.players.find((entry) => entry.id === player.id);
    if (!before?.alive || before.weapon_item !== item || before.motion?.pawn_entity !== player.motion?.pawn_entity
      || before.motion?.active_weapon_entity !== player.motion?.active_weapon_entity) break;
    if (Number(zoomed(before)) !== target) {
      const progress = zoomProgress(item, target, (tick - change) / tickRate);
      return target === 1 ? progress : 1 - progress;
    }
  }
  return target;
}

export function povIronsightOpacity(opacity: PlayerMaterialOpacity, ironsight: number): number {
  const cover = 1 - ironsight;
  switch (opacity.mode) {
    case 'constant': return opacity.value;
    case 'ironsightPower': return cover ** opacity.exponent;
    case 'ironsightScale': return cover * opacity.scale;
  }
}

export function povZoomFov(item: number, level: number, transition?: PovZoomTransition): number {
  const optics = POV_WEAPON_ZOOM[item];
  const target = (level === 1 ? optics?.zoom1Fov : level === 2 ? optics?.zoom2Fov : null) ?? POV_UNZOOMED_FOV;
  if (transition === undefined) return target;
  const start = povZoomFov(item, transition.fromLevel);
  return start + (target - start) * zoomProgress(item, level, transition.elapsedSeconds);
}

/** Three.js vertical degrees from Source's horizontal 4:3 angle. */
export { verticalFov as povVerticalFov };

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function smoothstep(t: number): number {
  return t * t * (3 - 2 * t);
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

/** In-eye hold and fade. Replays with only remaining time use a fixed end-relative fade. */
export function povFlashAlpha(flashRemaining: number, flashMaxAlpha: number, flashDuration?: number): number {
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return 0;
  const fadeSeconds = flashDuration !== undefined && flashDuration > 0
    ? flashDuration - Math.min(0.5, flashDuration / 4)
    : 0.75;
  return clamp(flashMaxAlpha / 255, 0, 1) * smoothstep(clamp(flashRemaining / fadeSeconds, 0, 1));
}

const observerFlashOpacity = 0.6;
// The retained legacy in-eye demo controls stay readable even with the spectator cvar at 1.
const observerFlashPeak = 0.12;
const observerFlashFadeSeconds = 2;

export interface PovScreenOverlay {
  readonly hideViewModelWhenZoomed: boolean;
  readonly scopeAlpha: number;
  readonly scopeTransition?: PovZoomTransition & { readonly item: number; readonly toLevel: number };
  /** The current rifle sight, including on frames outside a zoom transition. */
  readonly rifleScope?: {
    readonly item: number;
    readonly zoomLevel: number;
    /** Display-space RGB in [0, 1]. Defaults to the green CS2 scope dot. */
    readonly dotColor?: readonly [number, number, number];
  };
  readonly flashRemaining: number;
  readonly flashMaxAlpha: number;
  /** Total duration of the current blind event in seconds, when carried by the replay. */
  readonly flashDuration?: number;
  /** Demo playback defaults to observer. In-eye mode simulates the flashed player's view. */
  readonly flashMode?: 'observer' | 'in-eye';
  /** Scale of the observer overlay, from 0 (disabled) to 1. Defaults to 0.6. */
  readonly observerFlashOpacity?: number;
  /** Normalized weapon inaccuracy and player movement, respectively. */
  readonly scopeInaccuracy: number;
  readonly movement: number;
}

function zoomOpacity(transition: NonNullable<PovScreenOverlay['scopeTransition']>): number {
  const { item, fromLevel, toLevel, elapsedSeconds } = transition;
  const start = Number(fromLevel > 0);
  const target = Number(toLevel > 0);
  return start + (target - start) * zoomProgress(item, toLevel, elapsedSeconds);
}

function scopeOpacity(state: PovScreenOverlay): number {
  const transition = state.scopeTransition;
  if (transition === undefined) return state.hideViewModelWhenZoomed ? clamp(state.scopeAlpha, 0, 1) : 0;
  return POV_WEAPON_ZOOM[transition.item]?.hideViewModelWhenZoomed ? zoomOpacity(transition) : 0;
}

function flashOpacity(state: PovScreenOverlay): number {
  const { flashRemaining, flashMaxAlpha, flashDuration } = state;
  if (state.flashMode === 'in-eye') return povFlashAlpha(flashRemaining, flashMaxAlpha, flashDuration);
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return 0;
  const fadeSeconds = flashDuration !== undefined && flashDuration > 0
    ? Math.min(flashDuration, observerFlashFadeSeconds)
    : observerFlashFadeSeconds;
  const remaining = clamp(flashRemaining / fadeSeconds, 0, 1);
  return observerFlashPeak * clamp(state.observerFlashOpacity ?? observerFlashOpacity, 0, 1)
    * clamp(flashMaxAlpha / 255, 0, 1) * remaining ** 3;
}

const overlayFragmentInterface = `
uniform float flash;
in vec2 uv;
out vec4 color;`;

const flashFragment = `
  vec2 center = vec2(uv.x, 1.0 - uv.y) - 0.5;
  float bloom = 1.0 - smoothstep(0.0, 1.0, dot(2.0 * center, 2.0 * center));
  float flashAlpha = flash * mix(0.84, 0.98, bloom);
  vec3 flashTint = mix(vec3(1.0, 0.97, 0.92), vec3(1.0, 0.996, 0.985), bloom);
  color = vec4(flashTint * flashAlpha, flashAlpha);`;

const fragmentShader = `
precision highp float;
uniform vec2 apertureScale;
uniform float scope;
uniform float lineBlur;
uniform float lineBlurWidth;${overlayFragmentInterface}
uniform sampler2D scopeCircle;
uniform sampler2D scopeLens;
uniform sampler2D scopeLineBlur;
void main() {${flashFragment}
  if (scope > 0.0) {
    vec2 p = center * apertureScale;
    vec2 lensUv = clamp(p + 0.5, 0.0, 1.0);
    float mask = texture(scopeCircle, lensUv).a;
    vec4 lens = texture(scopeLens, lensUv);
    // Retain the authored glass rim while leaving the central scene at its tonemapped luminance.
    float glass = lens.a * smoothstep(0.65, 0.97, 2.0 * length(p));
    // Coverage of a one-pixel line. At an even viewport center it straddles two pixels.
    vec2 pixelDistance = abs(p) / fwidth(p);
    float sharp = 0.65 * clamp(1.0 - min(pixelDistance.x, pixelDistance.y), 0.0, 1.0);
    float stroke = sharp;
    if (lineBlur > 0.0) {
      // The authored line runs vertically. Rotate the same image for the horizontal line.
      float vertical = texture(scopeLineBlur, vec2(p.x / lineBlurWidth + 0.5, lensUv.y)).a;
      float horizontal = texture(scopeLineBlur, vec2(p.y / lineBlurWidth + 0.5, lensUv.x)).a;
      stroke = mix(sharp, 0.70 * max(vertical, horizontal), lineBlur);
    }
    float clear = (1.0 - mask) * (1.0 - stroke);
    color += scope * (1.0 - flashAlpha) * vec4(lens.rgb * glass * clear, 1.0 - clear * (1.0 - glass));
  }
}
`;

const rifleFragmentShader = `
precision highp float;
uniform vec2 apertureScale;
uniform float sightOpacity;
uniform float sightBlur;
uniform vec3 dotColor;${overlayFragmentInterface}
void main() {${flashFragment}
  vec2 p = center * apertureScale;
  float radius = length(p);
  float rim = smoothstep(0.46, 0.50, radius) * (1.0 - smoothstep(0.53, 0.64, radius));
  float housing = 0.30 * rim + 0.10 * smoothstep(0.52, 0.84, radius);

  // Keep the reticle circular in framebuffer pixels, including portrait apertures.
  float pixels = length(p / fwidth(p));
  float coreRadius = max(0.95, 0.0038 / fwidth(p.x));
  float core = 1.0 - smoothstep(coreRadius - 0.5, coreRadius + 0.5, pixels);
  float sigma = coreRadius * mix(0.65, 2.4, sightBlur);
  float blurred = exp(-0.5 * pow(pixels / sigma, 2.0));
  float halo = exp(-0.5 * pow(pixels / (2.0 * sigma + coreRadius), 2.0));
  float dotAlpha = mix(0.88 * core, 0.29 * blurred, sightBlur) + 0.15 * halo;
  vec3 tint = mix(dotColor, vec3(1.0), 0.27 * core * (1.0 - sightBlur));
  dotAlpha = min(dotAlpha, 1.0);
  color += sightOpacity * (1.0 - flashAlpha) * vec4(tint * dotAlpha, dotAlpha + housing * (1.0 - dotAlpha));
}
`;

const rifleDotColor = [0.32, 1, 0.09] as const;
const overlayVertexShader = `precision highp float; in vec3 position; out vec2 uv;
  void main() { uv = 0.5 * (position.xy + 1.0); gl_Position = vec4(position, 1.0); }`;
const overlayMaterial = { glslVersion: GLSL3, vertexShader: overlayVertexShader,
  transparent: true, premultipliedAlpha: true, depthTest: false, depthWrite: false, toneMapped: false } as const;

/** Blend over the tonemapped destination. The caller owns its render target and aperture/scissor. */
export class PovScreenOverlayPass {
  private readonly uniforms = {
    apertureScale: { value: new Vector2() }, scope: { value: 0 }, flash: { value: 0 },
    lineBlur: { value: 0 }, lineBlurWidth: { value: 0 },
    scopeCircle: { value: null as Texture | null },
    scopeLens: { value: null as Texture | null },
    scopeLineBlur: { value: null as Texture | null },
  };
  private sprites: NativeUtilitySpriteBundle | null = null;
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly material = new RawShaderMaterial({
    ...overlayMaterial, uniforms: this.uniforms, fragmentShader,
  });
  private readonly rifleUniforms = {
    apertureScale: { value: new Vector2() }, sightOpacity: { value: 0 }, sightBlur: { value: 0 },
    dotColor: { value: new Vector3() }, flash: this.uniforms.flash,
  };
  private readonly rifleMaterial = new RawShaderMaterial({
    ...overlayMaterial, uniforms: this.rifleUniforms, fragmentShader: rifleFragmentShader,
  });
  private readonly triangle = new Mesh(this.geometry, this.material);
  private readonly camera = new OrthographicCamera();
  private readonly scene = new Scene();

  constructor() {
    this.triangle.frustumCulled = false;
    this.scene.add(this.triangle);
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
    const scope = this.sprites === null ? 0 : scopeOpacity(state);
    const transition = state.scopeTransition;
    const item = transition?.item ?? state.rifleScope?.item;
    const sight = item === 8 || item === 39
      ? transition === undefined ? Number(state.rifleScope!.zoomLevel > 0) : zoomOpacity(transition)
      : 0;
    const flash = flashOpacity(state);
    if (width <= 0 || height <= 0 || (scope === 0 && sight === 0 && flash === 0)) return;
    const shortSide = Math.min(width, height);
    const movementBlur = smoothstep(clamp((state.movement - 0.25) / 0.6, 0, 1));
    const blur = Math.max(clamp(state.scopeInaccuracy, 0, 1), movementBlur);
    if (sight > 0) {
      const lensSize = (item === 8 ? 0.55 : 0.51) * shortSide;
      this.rifleUniforms.apertureScale.value.set(width / lensSize, height / lensSize);
      this.rifleUniforms.sightOpacity.value = sight;
      this.rifleUniforms.sightBlur.value = blur;
      this.rifleUniforms.dotColor.value.fromArray(state.rifleScope?.dotColor ?? rifleDotColor);
      this.triangle.material = this.rifleMaterial;
    } else {
      // At 1728 × 972, the authored circle's alpha falloff leaves 764 visible pixels.
      const lensSize = (790 / 972) * shortSide;
      this.uniforms.apertureScale.value.set(width / lensSize, height / lensSize);
      this.uniforms.scope.value = scope;
      this.uniforms.lineBlur.value = blur;
      this.uniforms.lineBlurWidth.value = (7 + 21 * blur) / 790;
      this.triangle.material = this.material;
    }
    this.uniforms.flash.value = flash;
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
    this.rifleMaterial.dispose();
  }
}
