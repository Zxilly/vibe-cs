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

const WEAPON_ITEM_ID = {
  aug: 8,
  awp: 9,
  g3sg1: 11,
  scar20: 38,
  sg553: 39,
  ssg08: 40,
} as const;

type RifleSightItemId = typeof WEAPON_ITEM_ID.aug | typeof WEAPON_ITEM_ID.sg553;

function isRifleSightItem(item: number | undefined): item is RifleSightItemId {
  return item === WEAPON_ITEM_ID.aug || item === WEAPON_ITEM_ID.sg553;
}

const POV_FLASH_MODE = {
  observer: 'observer',
  inEye: 'in-eye',
} as const;

type PovFlashMode = (typeof POV_FLASH_MODE)[keyof typeof POV_FLASH_MODE];

const POV_OPTICS_CONFIG = {
  weaponProfiles: {
    sniperZoomTime: [0.05, 0.05, 0.05] as const,
    awp: {
      zoom1Fov: 40,
      zoom2Fov: 10,
      hideViewModelWhenZoomed: true,
    },
    sniper: {
      zoom1Fov: 40,
      zoom2Fov: 15,
      hideViewModelWhenZoomed: true,
    },
    ironsights: {
      zoom1Fov: 45,
      zoom2Fov: null,
      zoomTime: [0.06, 0.10, 0] as const,
      hideViewModelWhenZoomed: false,
    },
  },
  camera: {
    standingEyeHeight: 64,
    crouchedEyeHeight: 46,
    crouchEyeDelta: 18,
    maxPitchDeg: 89.9,
    yawWrapHalfDeg: 180,
    yawWrapFullDeg: 360,
  },
  bobAndSway: {
    maxHorizontalSpeed: 250,
    bobFrequencyHz: 1.7,
    crouchStrideDampening: 0.55,
    maxAngularVelocityDegPerSec: 360,
    maxAirVerticalSpeed: 260,
    offset: {
      xStride: 0.44,
      xTurn: 0.62,
      yStride: 0.32,
      yLook: 0.33,
      yAir: 0.55,
      yCrouch: 0.14,
      zStride: 0.28,
    },
    rotation: {
      yawTurn: 1.8,
      pitchStride: 0.65,
      pitchLook: 1.6,
      pitchAir: 1.1,
      rollStride: 0.85,
      rollTurn: 1.2,
    },
  },
  flash: {
    maxAlphaByte: 255,
    inEyeMaxHoldSeconds: 0.5,
    inEyeHoldDivisor: 4,
    inEyeFallbackFadeSeconds: 0.75,
    observerDefaultOpacity: 0.6,
    // The retained legacy in-eye demo controls stay readable even with the spectator cvar at 1.
    observerPeakIntensity: 0.12,
    observerFadeSeconds: 2,
    observerFadeExponent: 3,
    screenshotGamma: 2.2,
    screenshotLinearGain: 4.0,
    srgbEotf: {
      highScale: 0.9478673338890076,
      highOffset: 0.0521327033638954,
      gamma: 2.4,
      lowScale: 0.077399380505085,
      threshold: 0.04045,
    },
  },
  overlay: {
    scopeTextureKeys: ['scopeCircle', 'scopeLens', 'scopeLineBlur'] as const,
    movementBlurStart: 0.25,
    movementBlurRange: 0.6,
    derivativeEpsilon: 1e-6,
    sniper: {
      // At 1728 × 972, the authored circle's alpha falloff leaves 764 visible pixels.
      referenceLensPx: 790,
      referenceViewportHeightPx: 972,
      lineBlurBasePx: 7,
      lineBlurRangePx: 21,
      defaultLineBlurWidth: 0.01,
      glassRimStart: 0.65,
      glassRimEnd: 0.97,
      sharpLineOpacity: 0.65,
      blurredLineOpacity: 0.70,
    },
    rifle: {
      defaultDotColor: [0.32, 1, 0.09] as const,
      lensRatioByItem: {
        [WEAPON_ITEM_ID.aug]: 0.55,
        [WEAPON_ITEM_ID.sg553]: 0.51,
      } satisfies Record<RifleSightItemId, number>,
      rimInnerStart: 0.46,
      rimInnerEnd: 0.50,
      rimOuterStart: 0.53,
      rimOuterEnd: 0.64,
      rimOpacity: 0.30,
      vignetteStart: 0.52,
      vignetteEnd: 0.84,
      vignetteOpacity: 0.10,
      minCoreRadiusPx: 0.95,
      coreUvRadius: 0.0038,
      sigmaMinScale: 0.65,
      sigmaMaxScale: 2.4,
      sharpDotOpacity: 0.88,
      blurredDotOpacity: 0.29,
      haloOpacity: 0.15,
      coreWhiteMix: 0.27,
    },
  },
} as const;

type ScopeTextureKey = (typeof POV_OPTICS_CONFIG.overlay.scopeTextureKeys)[number];

const awp: PovWeaponOptics = {
  ...POV_OPTICS_CONFIG.weaponProfiles.awp,
  zoomTime: POV_OPTICS_CONFIG.weaponProfiles.sniperZoomTime,
};
const sniper: PovWeaponOptics = {
  ...POV_OPTICS_CONFIG.weaponProfiles.sniper,
  zoomTime: POV_OPTICS_CONFIG.weaponProfiles.sniperZoomTime,
};
const ironsights: PovWeaponOptics = POV_OPTICS_CONFIG.weaponProfiles.ironsights;

export const POV_WEAPON_ZOOM: Readonly<Partial<Record<number, PovWeaponOptics>>> = Object.freeze({
  [WEAPON_ITEM_ID.aug]: ironsights,
  [WEAPON_ITEM_ID.awp]: awp,
  [WEAPON_ITEM_ID.g3sg1]: sniper,
  [WEAPON_ITEM_ID.scar20]: sniper,
  [WEAPON_ITEM_ID.sg553]: ironsights,
  [WEAPON_ITEM_ID.ssg08]: sniper,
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
  const { standingEyeHeight, crouchedEyeHeight, crouchEyeDelta } = POV_OPTICS_CONFIG.camera;
  if (duckViewOffset != null && duckViewOffset >= crouchedEyeHeight && duckViewOffset <= standingEyeHeight) {
    return duckViewOffset;
  }
  return standingEyeHeight - crouchEyeDelta * clamp(Number.isFinite(duck) ? duck : 0, 0, 1);
}

export interface PovCameraAngles { yaw: number; pitch: number }

/** Supply the resolved residual punch in Source degrees, positive pitch down. */
export function solvePovCameraAngles(
  yaw: number, pitch: number, aimPunchPitch: number, aimPunchYaw: number,
  out: PovCameraAngles = { yaw: 0, pitch: 0 },
): PovCameraAngles {
  const { maxPitchDeg, yawWrapHalfDeg, yawWrapFullDeg } = POV_OPTICS_CONFIG.camera;
  const punchedYaw = yaw + aimPunchYaw;
  out.yaw = ((punchedYaw + yawWrapHalfDeg) % yawWrapFullDeg + yawWrapFullDeg) % yawWrapFullDeg - yawWrapHalfDeg;
  out.pitch = clamp(pitch + aimPunchPitch, -maxPitchDeg, maxPitchDeg);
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
  const {
    maxHorizontalSpeed, bobFrequencyHz, crouchStrideDampening, maxAngularVelocityDegPerSec, maxAirVerticalSpeed,
    offset, rotation,
  } = POV_OPTICS_CONFIG.bobAndSway;
  const movement = clamp(horizontalSpeed / maxHorizontalSpeed, 0, 1);
  const crouch = clamp(duck, 0, 1);
  const phase = Math.PI * 2 * bobFrequencyHz * sourceTimeSeconds;
  const stride = airborne ? 0 : movement * (1 - crouchStrideDampening * crouch);
  const turn = clamp(yawVelocity / maxAngularVelocityDegPerSec, -1, 1);
  const look = clamp(pitchVelocity / maxAngularVelocityDegPerSec, -1, 1);
  const air = airborne ? clamp(verticalSpeed / maxAirVerticalSpeed, -1, 1) : 0;
  out.x = offset.xStride * stride * Math.sin(phase) - offset.xTurn * turn;
  out.y = offset.yStride * stride * Math.cos(2 * phase) - offset.yLook * look - offset.yAir * air - offset.yCrouch * crouch;
  out.z = offset.zStride * stride * Math.sin(2 * phase);
  out.yaw = -rotation.yawTurn * turn;
  out.pitch = rotation.pitchStride * stride * Math.sin(2 * phase) - rotation.pitchLook * look + rotation.pitchAir * air;
  out.roll = rotation.rollStride * stride * Math.sin(phase) - rotation.rollTurn * turn;
  return out;
}

/** In-eye hold and fade. Replays with only remaining time use a fixed end-relative fade. */
export function povFlashAlpha(flashRemaining: number, flashMaxAlpha: number, flashDuration?: number): number {
  const { maxAlphaByte, inEyeMaxHoldSeconds, inEyeHoldDivisor, inEyeFallbackFadeSeconds } = POV_OPTICS_CONFIG.flash;
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return 0;
  const fadeSeconds = flashDuration !== undefined && flashDuration > 0
    ? flashDuration - Math.min(inEyeMaxHoldSeconds, flashDuration / inEyeHoldDivisor)
    : inEyeFallbackFadeSeconds;
  return clamp(flashMaxAlpha / maxAlphaByte, 0, 1) * smoothstep(clamp(flashRemaining / fadeSeconds, 0, 1));
}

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
  readonly flashMode?: PovFlashMode;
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
  const {
    maxAlphaByte, observerDefaultOpacity, observerPeakIntensity, observerFadeSeconds, observerFadeExponent,
  } = POV_OPTICS_CONFIG.flash;
  const { flashRemaining, flashMaxAlpha, flashDuration } = state;
  if (!(flashRemaining > 0 && flashMaxAlpha > 0)) return [0, 0];
  const peak = clamp(flashMaxAlpha / maxAlphaByte, 0, 1);
  const duration = flashDuration ?? Math.max(flashRemaining, observerFadeSeconds);
  if (state.flashMode === POV_FLASH_MODE.inEye) {
    return [povFlashAlpha(flashRemaining, flashMaxAlpha, flashDuration),
      peak * smoothstep(clamp(flashRemaining / duration, 0, 1))];
  }
  const observer = observerPeakIntensity * clamp(state.observerFlashOpacity ?? observerDefaultOpacity, 0, 1) * peak;
  const remaining = clamp(flashRemaining / Math.min(duration, observerFadeSeconds), 0, 1);
  return [observer * remaining ** observerFadeExponent, observer * smoothstep(clamp(flashRemaining / duration, 0, 1))];
}

const placeholderRgba = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
placeholderRgba.minFilter = LinearFilter;
placeholderRgba.magFilter = LinearFilter;
placeholderRgba.generateMipmaps = false;
placeholderRgba.needsUpdate = true;

const tslSrgbEotf = Fn(([c]: [Node<'vec3'>]): Node<'vec3'> => {
  const { highScale, highOffset, gamma, lowScale, threshold } = POV_OPTICS_CONFIG.flash.srgbEotf;
  const clamped = max(c, vec3(0.0));
  const high = pow(clamped.mul(highScale).add(highOffset), vec3(gamma));
  const low = clamped.mul(lowScale);
  return mix(high, low, clamped.lessThanEqual(threshold).toVec3());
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
  private readonly lineBlurWidthUniform = uniform(POV_OPTICS_CONFIG.overlay.sniper.defaultLineBlurWidth);
  private readonly scopeCircleNode = texture(placeholderRgba, uv());
  private readonly scopeLensNode = texture(placeholderRgba, uv());
  private readonly scopeLineBlurNode = texture(placeholderRgba, uv());
  private readonly ownedScopeTextures: Record<ScopeTextureKey, Texture | null> = {
    scopeCircle: null,
    scopeLens: null,
    scopeLineBlur: null,
  };

  private readonly rifleApertureScale = uniform(new Vector2(1, 1));
  private readonly sightOpacityUniform = uniform(0);
  private readonly sightBlurUniform = uniform(0);
  private readonly dotColorUniform = uniform(new Vector3(...POV_OPTICS_CONFIG.overlay.rifle.defaultDotColor));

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
    const { derivativeEpsilon, sniper: sniperOverlay, rifle: rifleOverlay } = POV_OPTICS_CONFIG.overlay;
    const { screenshotGamma, screenshotLinearGain } = POV_OPTICS_CONFIG.flash;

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
        const glass = lens.a.mul(tslSmoothstep(sniperOverlay.glassRimStart, sniperOverlay.glassRimEnd, length(p).mul(2.0))).toConst();
        // Coverage of a one-pixel line. At an even viewport center it straddles two pixels.
        const pixelDistance = abs(p).div(max(fwidth(p), vec2(derivativeEpsilon))).toConst();
        const sharp = tslClamp(float(1.0).sub(min(pixelDistance.x, pixelDistance.y)), 0.0, 1.0)
          .mul(sniperOverlay.sharpLineOpacity)
          .toConst();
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
          stroke.assign(mix(sharp, max(vertical, horizontal).mul(sniperOverlay.blurredLineOpacity), this.lineBlurUniform));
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
      const rim = tslSmoothstep(rifleOverlay.rimInnerStart, rifleOverlay.rimInnerEnd, radius)
        .mul(float(1.0).sub(tslSmoothstep(rifleOverlay.rimOuterStart, rifleOverlay.rimOuterEnd, radius)));
      const housing = rim.mul(rifleOverlay.rimOpacity)
        .add(tslSmoothstep(rifleOverlay.vignetteStart, rifleOverlay.vignetteEnd, radius).mul(rifleOverlay.vignetteOpacity))
        .toConst();

      // Keep the reticle circular in framebuffer pixels, including portrait apertures.
      const fw = max(fwidth(p), vec2(derivativeEpsilon)).toConst();
      const pixels = length(p.div(fw)).toConst();
      const coreRadius = max(float(rifleOverlay.minCoreRadiusPx), float(rifleOverlay.coreUvRadius).div(fw.x)).toConst();
      const core = float(1.0).sub(tslSmoothstep(coreRadius.sub(0.5), coreRadius.add(0.5), pixels)).toConst();
      const sigma = coreRadius.mul(mix(rifleOverlay.sigmaMinScale, rifleOverlay.sigmaMaxScale, this.sightBlurUniform)).toConst();
      const blurred = exp(pow(pixels.div(sigma), float(2.0)).mul(-0.5)).toConst();
      const halo = exp(pow(pixels.div(sigma.mul(2.0).add(coreRadius)), float(2.0)).mul(-0.5)).toConst();
      const dotAlpha = min(
        mix(core.mul(rifleOverlay.sharpDotOpacity), blurred.mul(rifleOverlay.blurredDotOpacity), this.sightBlurUniform)
          .add(halo.mul(rifleOverlay.haloOpacity)),
        float(1.0),
      ).toConst();
      const tint = mix(
        this.dotColorUniform,
        vec3(1.0),
        core.mul(rifleOverlay.coreWhiteMix).mul(float(1.0).sub(this.sightBlurUniform)),
      );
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
      const flashContribution = pow(tslClamp(screenshot, 0.0, 1.0), vec3(screenshotGamma))
        .mul(screenshotLinearGain)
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
    } as const satisfies Record<ScopeTextureKey, typeof this.scopeCircleNode>;
    for (const key of POV_OPTICS_CONFIG.overlay.scopeTextureKeys) {
      this.ownedScopeTextures[key]?.dispose();
      // This pass composites over the already tonemapped output.
      const next = sprites === null ? null : createTexture(sprites.native.textures[key], false, 'clamp');
      this.ownedScopeTextures[key] = next;
      nodeByKey[key].value = next ?? placeholderRgba;
    }
  }

  render(renderer: WebGPURenderer, width: number, height: number, state: PovScreenOverlay): void {
    const { movementBlurStart, movementBlurRange, sniper: sniperOverlay, rifle: rifleOverlay } = POV_OPTICS_CONFIG.overlay;
    const scope = this.sprites === null ? 0 : scopeOpacity(state);
    const transition = state.scopeTransition;
    const item = transition?.item ?? state.rifleScope?.item;
    const rifleSightItem = isRifleSightItem(item) ? item : null;
    const sight = rifleSightItem !== null
      ? transition === undefined ? Number((state.rifleScope?.zoomLevel ?? 0) > 0) : zoomOpacity(transition)
      : 0;
    const [flashAlpha, screenshotAlpha] = povFlashAlphas(state);
    if (width <= 0 || height <= 0
      || (scope === 0 && sight === 0 && flashAlpha === 0 && state.flashCaptureOnsetTick === undefined)) return;

    const shortSide = Math.min(width, height);
    const movementBlur = smoothstep(clamp((state.movement - movementBlurStart) / movementBlurRange, 0, 1));
    const blur = Math.max(clamp(state.scopeInaccuracy, 0, 1), movementBlur);
    if (sight > 0 && rifleSightItem !== null) {
      const lensSize = rifleOverlay.lensRatioByItem[rifleSightItem] * shortSide;
      this.rifleApertureScale.value.set(width / lensSize, height / lensSize);
      this.sightOpacityUniform.value = sight;
      this.sightBlurUniform.value = blur;
      this.dotColorUniform.value.fromArray(state.rifleScope?.dotColor ?? rifleOverlay.defaultDotColor);
      this.quad.material = this.rifleMaterial;
    } else {
      const lensSize = (sniperOverlay.referenceLensPx / sniperOverlay.referenceViewportHeightPx) * shortSide;
      this.scopeApertureScale.value.set(width / lensSize, height / lensSize);
      this.scopeOpacityUniform.value = scope;
      this.lineBlurUniform.value = blur;
      this.lineBlurWidthUniform.value =
        (sniperOverlay.lineBlurBasePx + sniperOverlay.lineBlurRangePx * blur) / sniperOverlay.referenceLensPx;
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
