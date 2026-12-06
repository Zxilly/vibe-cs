import type { BombPhase } from '../map/replayModel';

export const SCENE3D_THEME_TOKENS = {
  media: '--color-media',
  sky: '--color-map-sky',
  teamA: '--color-accent',
  teamB: '--color-team-b',
  onMedia: '--color-on-media',
  planted: '--color-fail',
  defused: '--color-ok',
  exploded: '--color-neutral-400',
  path: '--color-accent-400',
  issue: '--color-fail-text',
} as const satisfies Record<string, `--color-${string}`>;

export type Scene3DThemeTokenKey = keyof typeof SCENE3D_THEME_TOKENS;

export const CAMERA_CONFIG = {
  defaultFov: 55,
  near: 2,
  far: 50_000,
  /** The game's own range in skybox units: twice the map's half diagonal. */
  skyboxFar: 56_756,
  /** A short display cone conveys FOV/orientation, not the renderer's far limit. */
  plannedFrustumFar: 192,
  defaultPovHorizontalFov: 90,
  initialPosition: [800, 1_000, 800] as const,
  resetOffset: [650, 850, 650] as const,
  playerTargetHeight: 32,
  followTargetHeight: 48,
  followBackDistance: 260,
  followHeightOffset: 160,
  fitPadding: 64,
  controls: {
    smoothTime: 0.18,
    draggingSmoothTime: 0.08,
    minDistance: 24,
    maxDistance: 30_000,
    minKeyPanStep: 32,
    keyPanDistanceScale: 0.08,
  },
  exposureCut: {
    maxSeconds: 0.25,
    maxDistanceSquared: 128 ** 2,
    minRotationDot: Math.cos(Math.PI / 8),
    maxFovDelta: 15,
    stationaryDistanceEpsilon: 1e-8,
    stationaryRotationEpsilon: 1e-8,
    stationaryFovEpsilon: 1e-6,
  },
} as const;

export const ARROW_PAN_DIRECTION = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
} as const satisfies Record<string, readonly [number, number]>;

export type ArrowPanKey = keyof typeof ARROW_PAN_DIRECTION;

export const PLAYER_HULL_CONFIG = {
  /** The player hull: 72 units standing, 54 crouched; the eyes 64 and 46. */
  bodyRadius: 16,
  standingHeight: 72,
  crouchDelta: 18,
  standingEyeClearance: 64,
  crouchEyeDelta: 16,
  capsuleCapSegments: 4,
  capsuleRadialSegments: 8,
  ring: {
    radius: 18,
    tube: 1.8,
    radialSegments: 4,
    tubularSegments: 24,
    elevationY: 2,
  },
  selectedRing: {
    radius: 21,
    tube: 3.2,
    radialSegments: 4,
    tubularSegments: 32,
  },
  selectedRingLerp: 0.35,
  headingLength: 96,
  headingOpacity: 0.8,
  shadowRadius: 58,
  shadowHeight: 80,
  proxyPlayerIdKey: 'playerId',
} as const;

export function playerHullHeight(duck: number): number {
  return PLAYER_HULL_CONFIG.standingHeight - PLAYER_HULL_CONFIG.crouchDelta * duck;
}

export const BOMB_PHASE = {
  planted: 'planted',
  defused: 'defused',
  exploded: 'exploded',
} as const satisfies Record<BombPhase, BombPhase>;

export const BOMB_CONFIG = {
  /** The C4 without its model. */
  size: [16, 6, 11] as const,
  ringScale: 2.5,
  ringElevationY: 2,
  flyingGrenadeScale: 4,
  flyingSphereWidthSegments: 16,
  flyingSphereHeightSegments: 10,
} as const;

export const GPU_CAPABILITY = {
  textureCompressionBc: 'texture-compression-bc',
  bptc: 'EXT_texture_compression_bptc',
  s3tc: 'WEBGL_compressed_texture_s3tc',
  s3tcSrgb: 'WEBGL_compressed_texture_s3tc_srgb',
  textureCompressionS3tc: 'texture-compression-s3tc',
  rgtc: 'EXT_texture_compression_rgtc',
  colorBufferFloat: 'EXT_color_buffer_float',
  rg11b10ufloatRenderable: 'rg11b10ufloat-renderable',
} as const;

export type GpuCapability = (typeof GPU_CAPABILITY)[keyof typeof GPU_CAPABILITY] | (string & {});

export const VIEWPORT_CONFIG = {
  maxPixelRatio: 1.5,
  /** Above every map. The plane stays attached so toggling never recompiles. */
  noCutaway: 1e7,
  clickDragThresholdPx: 4,
  primaryMouseButton: 0,
  maxFrameDeltaSeconds: 0.1,
  defaultFrameDeltaSeconds: 1 / 60,
  themeObservedAttributes: ['class', 'style', 'data-theme'] as const,
  darkModeQuery: '(prefers-color-scheme: dark)',
  shellCacheLimit: 256,
  viewmodelShellCacheLimit: 128,
  freshMuzzleSeconds: 0.20,
  povMaxSpeedUnitsPerSec: 250,
  povSwayMaxDeltaSeconds: 0.25,
  shellGroundQueryDistance: 110,
  defaultSunAngularDiameter: 0.53,
} as const;
