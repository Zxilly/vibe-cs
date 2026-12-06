import {
  AddEquation, CustomBlending, DataTexture, FramebufferTexture, LinearFilter, NoBlending, OneFactor,
  OneMinusSrcAlphaFactor, RGBAFormat, UnsignedByteType, Vector2, Vector3, Vector4, type Texture,
} from 'three';
import {
  Fn, If, abs, clamp as tslClamp, exp, float, fwidth, length, max, min, mix, pow, smoothstep as tslSmoothstep,
  texture, uniform, uv, vec2, vec3, vec4,
} from 'three/tsl';
import { NodeMaterial, QuadMesh, type Node, type WebGPURenderer } from 'three/webgpu';

import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { PlayerMaterialOpacity } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
import { createTexture } from './mapSceneTextures';
import { verticalFov } from './sceneMath';
import { tslLinearToSrgb } from './tslCommon';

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

function clamp(value: number, minVal: number, maxVal: number): number {
  return Math.max(minVal, Math.min(maxVal, value));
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
  readonly flashOnsetTick?: number;
  readonly flashCaptureOnsetTick?: number;
  readonly flashViewId?: string;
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

/** Read the recorded onset and remaining duration for the current POV, including during scrubbing. */
export function replayPovFlash(
  frames: readonly ReplayFrameRecord[], player: ReplayPlayerRecord, tick: number, tickRate: number,
): Pick<PovScreenOverlay, 'flashRemaining' | 'flashMaxAlpha' | 'flashDuration'
  | 'flashOnsetTick' | 'flashCaptureOnsetTick' | 'flashViewId'> {
  const motion = player.motion;
  const remaining = motion?.flash_remaining ?? 0;
  const onset = motion?.flash_onset_tick ?? undefined;
  const next = frames[frameIndexAtTick(frames, tick) + 1]?.players.find((entry) => entry.id === player.id);
  const nextOnset = next?.motion?.flash_onset_tick;
  return {
    flashViewId: player.id, flashRemaining: remaining, flashMaxAlpha: motion?.flash_max_alpha ?? 0,
    ...(onset === undefined ? {} : { flashOnsetTick: onset, flashDuration: remaining + (tick - onset) / tickRate }),
    ...(nextOnset != null && nextOnset > tick ? { flashCaptureOnsetTick: nextOnset } : {}),
  };
}

export function povFlashAlphas(state: Pick<PovScreenOverlay, 'flashRemaining' | 'flashMaxAlpha'
  | 'flashDuration' | 'flashMode' | 'observerFlashOpacity'>): readonly [flash: number, screenshot: number] {
  const { flashRemaining, flashMaxAlpha, flashDuration } = state;
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return [0, 0];
  const peak = clamp(flashMaxAlpha / 255, 0, 1);
  const duration = flashDuration ?? Math.max(flashRemaining, observerFlashFadeSeconds);
  if (state.flashMode === 'in-eye') {
    return [povFlashAlpha(flashRemaining, flashMaxAlpha, flashDuration),
      peak * smoothstep(clamp(flashRemaining / duration, 0, 1))];
  }
  const observer = observerFlashPeak * clamp(state.observerFlashOpacity ?? observerFlashOpacity, 0, 1) * peak;
  const remaining = clamp(flashRemaining / Math.min(duration, observerFlashFadeSeconds), 0, 1);
  return [observer * remaining ** 3, observer * smoothstep(clamp(flashRemaining / duration, 0, 1))];
}

const rifleDotColor = [0.32, 1, 0.09] as const;

const placeholderRgba = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
placeholderRgba.minFilter = LinearFilter;
placeholderRgba.magFilter = LinearFilter;
placeholderRgba.generateMipmaps = false;
placeholderRgba.needsUpdate = true;

const tslSrgbEotf = Fn(([c]: [Node<'vec3'>]): Node<'vec3'> => {
  const clamped = max(c, vec3(0.0));
  const high = pow(clamped.mul(0.9478673338890076).add(0.0521327033638954), vec3(2.4));
  const low = clamped.mul(0.077399380505085);
  return mix(high, low, clamped.lessThanEqual(0.04045).toVec3());
});

function createPremultipliedOverlayMaterial(fragmentNode: Node<'vec4'>): NodeMaterial {
  const material = new NodeMaterial();
  material.fragmentNode = fragmentNode;
  material.transparent = true;
  // Fragment nodes output already-premultiplied RGB with independent alpha coverage.
  // Use explicit premultiplied hardware blend factors so NodeMaterial does not double-multiply.
  material.blending = CustomBlending;
  material.blendSrc = OneFactor;
  material.blendDst = OneMinusSrcAlphaFactor;
  material.blendEquation = AddEquation;
  material.premultipliedAlpha = false;
  material.depthTest = false;
  material.depthWrite = false;
  material.toneMapped = false;
  return material;
}

/** Blend over the tonemapped destination. The caller owns its render target and aperture/scissor. */
export class PovScreenOverlayPass {
  private readonly scopeApertureScale = uniform(new Vector2(1, 1));
  private readonly scopeOpacityUniform = uniform(0);
  private readonly lineBlurUniform = uniform(0);
  private readonly lineBlurWidthUniform = uniform(0.01);
  private readonly scopeCircleNode = texture(placeholderRgba, uv());
  private readonly scopeLensNode = texture(placeholderRgba, uv());
  private readonly scopeLineBlurNode = texture(placeholderRgba, uv());
  private readonly ownedScopeTextures: Record<'scopeCircle' | 'scopeLens' | 'scopeLineBlur', Texture | null> = {
    scopeCircle: null,
    scopeLens: null,
    scopeLineBlur: null,
  };

  private readonly rifleApertureScale = uniform(new Vector2(1, 1));
  private readonly sightOpacityUniform = uniform(0);
  private readonly sightBlurUniform = uniform(0);
  private readonly dotColorUniform = uniform(new Vector3(...rifleDotColor));

  private readonly sceneFrameNode = texture(placeholderRgba, uv());
  private readonly flashFrameNode = texture(placeholderRgba, uv());
  private readonly flashAlphaUniform = uniform(0);
  private readonly screenshotAlphaUniform = uniform(0);
  private sceneFrameTexture: FramebufferTexture | null = null;
  private flashCapture: { frame: FramebufferTexture; onset: number; viewId: string | undefined } | null = null;

  private sprites: NativeUtilitySpriteBundle | null = null;
  private readonly viewport = new Vector4();
  private readonly copyOrigin = new Vector2();

  readonly sniperMaterial: NodeMaterial;
  readonly rifleMaterial: NodeMaterial;
  readonly flashMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  constructor() {
    // Sniper scope overlay (QuadMesh uv() is top-left (0, 0) to bottom-right (1, 1)).
    const sniperNode = Fn((): Node<'vec4'> => {
      const center = uv().sub(0.5).toConst();
      const color = vec4(0.0).toVar();
      If(this.scopeOpacityUniform.greaterThan(0.0), () => {
        const p = center.mul(this.scopeApertureScale).toConst();
        const lensUv = tslClamp(p.add(0.5), 0.0, 1.0).toConst();
        const mask = texture(this.scopeCircleNode, lensUv).a.toConst();
        const lens = texture(this.scopeLensNode, lensUv).toConst();
        // Retain the authored glass rim while leaving the central scene at its tonemapped luminance.
        const glass = lens.a.mul(tslSmoothstep(0.65, 0.97, length(p).mul(2.0))).toConst();
        // Coverage of a one-pixel line. At an even viewport center it straddles two pixels.
        const pixelDistance = abs(p).div(max(fwidth(p), vec2(1e-6))).toConst();
        const sharp = tslClamp(float(1.0).sub(min(pixelDistance.x, pixelDistance.y)), 0.0, 1.0).mul(0.65).toConst();
        const stroke = sharp.toVar();
        If(this.lineBlurUniform.greaterThan(0.0), () => {
          // The authored line runs vertically. Rotate the same image for the horizontal line.
          const vertical = texture(
            this.scopeLineBlurNode,
            vec2(p.x.div(this.lineBlurWidthUniform).add(0.5), lensUv.y),
          ).a;
          const horizontal = texture(
            this.scopeLineBlurNode,
            vec2(p.y.div(this.lineBlurWidthUniform).add(0.5), lensUv.x),
          ).a;
          stroke.assign(mix(sharp, max(vertical, horizontal).mul(0.70), this.lineBlurUniform));
        });
        const clear = float(1.0).sub(mask).mul(float(1.0).sub(stroke)).toConst();
        const premultRgb = lens.rgb.mul(glass).mul(clear);
        const alpha = float(1.0).sub(clear.mul(float(1.0).sub(glass)));
        color.addAssign(vec4(premultRgb, alpha).mul(this.scopeOpacityUniform));
      });
      return color;
    })();

    // AUG / SG 553 rifle sight dot and scope housing overlay.
    const rifleNode = Fn((): Node<'vec4'> => {
      const center = uv().sub(0.5).toConst();
      const p = center.mul(this.rifleApertureScale).toConst();
      const radius = length(p).toConst();
      const rim = tslSmoothstep(0.46, 0.50, radius).mul(float(1.0).sub(tslSmoothstep(0.53, 0.64, radius)));
      const housing = rim.mul(0.30).add(tslSmoothstep(0.52, 0.84, radius).mul(0.10)).toConst();

      // Keep the reticle circular in framebuffer pixels, including portrait apertures.
      const fw = max(fwidth(p), vec2(1e-6)).toConst();
      const pixels = length(p.div(fw)).toConst();
      const coreRadius = max(float(0.95), float(0.0038).div(fw.x)).toConst();
      const core = float(1.0).sub(tslSmoothstep(coreRadius.sub(0.5), coreRadius.add(0.5), pixels)).toConst();
      const sigma = coreRadius.mul(mix(0.65, 2.4, this.sightBlurUniform)).toConst();
      const blurred = exp(pow(pixels.div(sigma), float(2.0)).mul(-0.5)).toConst();
      const halo = exp(pow(pixels.div(sigma.mul(2.0).add(coreRadius)), float(2.0)).mul(-0.5)).toConst();
      const dotAlpha = min(
        mix(core.mul(0.88), blurred.mul(0.29), this.sightBlurUniform).add(halo.mul(0.15)),
        float(1.0),
      ).toConst();
      const tint = mix(this.dotColorUniform, vec3(1.0), core.mul(0.27).mul(float(1.0).sub(this.sightBlurUniform)));
      const alpha = dotAlpha.add(housing.mul(float(1.0).sub(dotAlpha)));
      return vec4(tint.mul(dotAlpha), alpha).mul(this.sightOpacityUniform);
    })();

    // csgo_flashbang_overlay_pc_50_ps 0-0. Keep the native light contribution
    // in linear space and apply it to the already presented scene.
    const flashNode = Fn((): Node<'vec4'> => {
      const coord = uv();
      const scene = texture(this.sceneFrameNode, coord).level(float(0)).rgb.toConst();
      const screenshot = vec3(0.0).toVar();
      If(this.screenshotAlphaUniform.greaterThan(0.0), () => {
        screenshot.assign(texture(this.flashFrameNode, coord).level(float(0)).rgb);
      });
      const flashContribution = pow(tslClamp(screenshot, 0.0, 1.0), vec3(2.2))
        .mul(4.0)
        .mul(tslSrgbEotf(vec3(this.screenshotAlphaUniform)))
        .add(tslSrgbEotf(vec3(this.flashAlphaUniform)));
      const linear = tslSrgbEotf(scene).add(flashContribution);
      return vec4(tslLinearToSrgb(linear), 1.0);
    })();

    this.sniperMaterial = createPremultipliedOverlayMaterial(sniperNode);
    this.rifleMaterial = createPremultipliedOverlayMaterial(rifleNode);
    this.flashMaterial = new NodeMaterial();
    this.flashMaterial.fragmentNode = flashNode;
    this.flashMaterial.transparent = false;
    this.flashMaterial.premultipliedAlpha = false;
    this.flashMaterial.blending = NoBlending;
    this.flashMaterial.depthTest = false;
    this.flashMaterial.depthWrite = false;
    this.flashMaterial.toneMapped = false;

    this.quad = new QuadMesh(this.sniperMaterial);
    this.quad.frustumCulled = false;
  }

  /** Expose uniform references for inspection and testing. */
  get uniforms() {
    return {
      apertureScale: this.scopeApertureScale,
      scope: this.scopeOpacityUniform,
      lineBlur: this.lineBlurUniform,
      lineBlurWidth: this.lineBlurWidthUniform,
      scopeCircle: this.scopeCircleNode,
      scopeLens: this.scopeLensNode,
      scopeLineBlur: this.scopeLineBlurNode,
      rifleApertureScale: this.rifleApertureScale,
      sightOpacity: this.sightOpacityUniform,
      sightBlur: this.sightBlurUniform,
      dotColor: this.dotColorUniform,
      sceneFrame: this.sceneFrameNode,
      flashFrame: this.flashFrameNode,
      flashAlpha: this.flashAlphaUniform,
      screenshotAlpha: this.screenshotAlphaUniform,
    };
  }

  setNativeSprites(sprites: NativeUtilitySpriteBundle | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    const nodeByKey = {
      scopeCircle: this.scopeCircleNode,
      scopeLens: this.scopeLensNode,
      scopeLineBlur: this.scopeLineBlurNode,
    } as const;
    for (const key of ['scopeCircle', 'scopeLens', 'scopeLineBlur'] as const) {
      this.ownedScopeTextures[key]?.dispose();
      // This pass composites over the already tonemapped output.
      const next = sprites === null ? null : createTexture(sprites.native.textures[key], false, 'clamp');
      this.ownedScopeTextures[key] = next;
      nodeByKey[key].value = next ?? placeholderRgba;
    }
  }

  render(renderer: WebGPURenderer, width: number, height: number, state: PovScreenOverlay): void {
    const scope = this.sprites === null ? 0 : scopeOpacity(state);
    const transition = state.scopeTransition;
    const item = transition?.item ?? state.rifleScope?.item;
    const sight = item === 8 || item === 39
      ? transition === undefined ? Number(state.rifleScope!.zoomLevel > 0) : zoomOpacity(transition)
      : 0;
    const [flashAlpha, screenshotAlpha] = povFlashAlphas(state);
    if (width <= 0 || height <= 0
      || (scope === 0 && sight === 0 && flashAlpha === 0 && state.flashCaptureOnsetTick === undefined)) return;

    const shortSide = Math.min(width, height);
    const movementBlur = smoothstep(clamp((state.movement - 0.25) / 0.6, 0, 1));
    const blur = Math.max(clamp(state.scopeInaccuracy, 0, 1), movementBlur);
    if (sight > 0) {
      const lensSize = (item === 8 ? 0.55 : 0.51) * shortSide;
      this.rifleApertureScale.value.set(width / lensSize, height / lensSize);
      this.sightOpacityUniform.value = sight;
      this.sightBlurUniform.value = blur;
      this.dotColorUniform.value.fromArray(state.rifleScope?.dotColor ?? rifleDotColor);
      this.quad.material = this.rifleMaterial;
    } else {
      // At 1728 × 972, the authored circle's alpha falloff leaves 764 visible pixels.
      const lensSize = (790 / 972) * shortSide;
      this.scopeApertureScale.value.set(width / lensSize, height / lensSize);
      this.scopeOpacityUniform.value = scope;
      this.lineBlurUniform.value = blur;
      this.lineBlurWidthUniform.value = (7 + 21 * blur) / 790;
      this.quad.material = this.sniperMaterial;
    }

    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      if (scope > 0 || sight > 0) this.quad.render(renderer);
      if (flashAlpha > 0) {
        const scene = this.copyFrame(renderer, width, height, this.sceneFrameTexture);
        this.sceneFrameTexture = scene;
        this.sceneFrameNode.value = scene;
        const capture = this.flashCapture;
        const matches = capture !== null && capture.onset === state.flashOnsetTick && capture.viewId === state.flashViewId;
        this.flashFrameNode.value = matches ? capture.frame : placeholderRgba;
        this.flashAlphaUniform.value = flashAlpha;
        this.screenshotAlphaUniform.value = matches ? screenshotAlpha : 0;
        this.quad.material = this.flashMaterial;
        this.quad.render(renderer);
      }
      if (state.flashCaptureOnsetTick !== undefined) {
        const frame = this.copyFrame(renderer, width, height, this.flashCapture?.frame ?? null);
        this.flashCapture = { frame, onset: state.flashCaptureOnsetTick, viewId: state.flashViewId };
      }
    } finally {
      renderer.autoClear = autoClear;
    }
  }

  private copyFrame(
    renderer: WebGPURenderer,
    width: number,
    height: number,
    target: FramebufferTexture | null,
  ): FramebufferTexture {
    if (target === null || target.image.width !== width || target.image.height !== height) {
      target?.dispose();
      target = new FramebufferTexture(width, height);
    }
    const activeTarget = renderer.getRenderTarget?.() ?? null;
    if (activeTarget !== null) {
      this.copyOrigin.set(activeTarget.viewport.x, activeTarget.viewport.y);
    } else {
      const vp = renderer.getViewport(this.viewport);
      const dpr = renderer.getPixelRatio?.() ?? 1;
      this.copyOrigin.set(Math.floor(vp.x * dpr), Math.floor(vp.y * dpr));
    }
    renderer.copyFramebufferToTexture(target, this.copyOrigin);
    return target;
  }

  dispose(): void {
    this.sceneFrameTexture?.dispose();
    this.sceneFrameTexture = null;
    this.sceneFrameNode.value = placeholderRgba;
    this.flashCapture?.frame.dispose();
    this.flashCapture = null;
    this.flashFrameNode.value = placeholderRgba;
    this.flashMaterial.dispose();
    this.setNativeSprites(null);
    this.sniperMaterial.dispose();
    this.rifleMaterial.dispose();
  }
}
