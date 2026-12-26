export interface Vec3 {
  x: number;
  y: number;
  z: number;
}

export type TeamSide = 'CT' | 'T';

export type CameraPreset = 'stream' | 'sandbox' | 'free' | 'overhead';
export type RenderQuality = 'low' | 'medium' | 'high' | 'ultra';
export type WeaponView = 'player' | 'right' | 'left' | 'hidden';

export interface ViewmodelProfile {
  left: boolean;
  fov: number;
  x: number;
  y: number;
  z: number;
}

export type MapLoadProgress = { mapId: string; mapName: string } & ({
  phase: 'manifest' | 'downloading' | 'decoding' | 'detail';
  loadedBytes: number;
  totalBytes: number;
  percent: number;
} | { phase: 'error'; emptyHost?: string });

export type CstvSourcePreset = 'singapore-a' | 'singapore-b' | 'custom' | 'demo' | 'none';

type RoundPhase =
  | 'warmup'
  | 'freezetime'
  | 'live'
  | 'bomb_planted'
  | 'over'
  | 'halftime';

/** Recorded in the same time base as SandboxFrame.tick. */
export interface SandboxWeaponAction {
  kind: 'draw' | 'fire' | 'reload' | 'inspect';
  startTick: number;
  /** Weapon gameplay animation state, e.g. alternating shots with Dual Berettas. */
  variant?: number;
  /** Next allowed attack for a draw or reload, before interruptions. */
  endTick?: number;
  /** The magazine was inserted, but the reload has not necessarily completed. */
  insertTick?: number;
  /** First tick of the return to idle, e.g. putting away an inspected item. */
  cancelTick?: number;
}

export interface HudItem {
  key: string;
  slot: number;
  quantity: number;
}

export interface SandboxSticker {
  id: number;
  /** Application order, 0–4. */
  slot: number;
  /** Model anchor. Multiple stickers can use the same anchor. */
  schemaSlot: number;
  wear: number;
  scale: number;
  /** Degrees. */
  rotation: number;
  offsetX: number;
  offsetY: number;
}

export interface SandboxItemPaint {
  defIndex: number;
  paintKit?: number;
  seed?: number;
  wear?: number;
}

export interface SandboxCharm {
  id: number;
  seed: number;
  /** Sticker inside a display case, independent of the five weapon slots. */
  stickerId?: number;
  /** Recorded mount location in weapon bind space. */
  anchor?: Vec3Tuple;
}

export interface SandboxPlayer {
  id: string;
  slot: number;
  steamId?: string;
  name: string;
  team: TeamSide;
  position: Vec3;
  /** Horizontal facing angle in degrees (Source 2 yaw). */
  yaw: number;
  /** Vertical look angle in degrees (Source 2 pitch). */
  pitch: number;
  /** Camera offset above the pawn origin in Source units. */
  eyeHeight?: number;
  /** Additive spectator pitch, yaw and roll. Does not change tactical aim. */
  cameraKick?: Vec3Tuple;
  /** Horizontal FOV override in degrees (4:3). */
  fov?: number;
  /** Low 36 bits of buttonstate1. Zero means idle, undefined means no command. */
  buttons?: number;
  health: number;
  armor: number;
  hasHelmet: boolean;
  hasDefuser: boolean;
  hasBomb: boolean;
  alive: boolean;
  activeWeapon: string;
  loadout?: HudItem[];
  weaponOwner?: string;
  placeName?: string;
  roundKills?: number;
  weaponDefIndex?: number;
  paintKit?: number;
  paintSeed?: number;
  paintWear?: number;
  stickers?: SandboxSticker[];
  charm?: SandboxCharm;
  characterDefIndex?: number;
  gloves?: SandboxItemPaint;
  viewmodel?: ViewmodelProfile;
  silenced?: boolean;
  weaponAction?: SandboxWeaponAction;
  ammo?: number;
  /** Reserve as reported by the weapon, in magazines on current demos. */
  reserveAmmo?: number;
  money: number;
  kills: number;
  deaths: number;
  assists: number;
  /** Remaining flashblind duration in seconds (0 when clear). */
  flashDuration: number;
  flashOnsetTick?: number;
  isScoped: boolean;
  isDucking: boolean;
  isPlanting: boolean;
  isDefusing: boolean;
  isShooting: boolean;
  colorIndex?: number;
}

export type GrenadeType =
  | 'smoke'
  | 'he'
  | 'flash'
  | 'molotov'
  | 'incendiary'
  | 'decoy';

export const GRENADE_TRAIL_SAMPLES = 48;

export interface SandboxGrenade {
  id: string;
  type: GrenadeType;
  position: Vec3;
  velocity?: Vec3;
  throwerTeam?: TeamSide;
  throwerName?: string;
  trail?: Vec3[];
  detonated?: boolean;
}

export interface SandboxSmoke {
  id: string;
  position: Vec3;
  radius: number;
  team?: TeamSide;
  startTick: number;
  endTick: number;
  /** Normalized density 0..1 for bloom/fade-in/fade-out. */
  opacity: number;
  /** Network dye in linear RGB. */
  color?: Vec3Tuple;
  /** Source units relative to the cloud centre, in the renderer's Y-up basis. */
  blasts?: { offset: Vec3; flash: number; recovery: number; surface: number }[];
  bullets?: { offset: Vec3; delta: Vec3; age: number; invLengthSq: number }[];
}

export interface SandboxInferno {
  id: string;
  positions: Vec3[];
  startTick: number;
  endTick: number;
}

export interface SandboxTracer {
  id: string;
  start: Vec3;
  end: Vec3;
  team: TeamSide;
  weapon?: string;
  tick: number;
  ttlSec: number;
}

export interface SandboxBomb {
  state: 'carried' | 'dropped' | 'planted' | 'defused' | 'exploded';
  position: Vec3;
  carrierId?: string;
  site?: 'A' | 'B';
  plantedAtTick?: number;
  fuseTimeRemainingSec?: number;
  isBeingDefused?: boolean;
  defuseTimeRemainingSec?: number;
}

export interface MatchScore {
  ctScore: number;
  tScore: number;
  ctName: string;
  tName: string;
  roundNumber: number;
  roundTimeRemainingSec: number;
  roundPhase: RoundPhase;
  winner?: TeamSide;
  sites?: { A: Vec3; B: Vec3 };
  mapName?: string;
}

export interface SandboxKillEvent {
  id: string;
  tick: number;
  attackerName: string;
  attackerTeam: TeamSide;
  victimName: string;
  victimTeam: TeamSide;
  weapon: string;
  headshot: boolean;
}

export interface SandboxObserver {
  name: string;
  mode: number;
  targetPlayerId?: string;
  position?: Vec3;
  yaw?: number;
  pitch?: number;
}

export interface SandboxFrame {
  observer?: SandboxObserver | null;
  tick: number;
  tickRate: number;
  /** Match clock in seconds (monotonic within a demo/broadcast). */
  matchTimeSec: number;
  /** Wall-clock capture or server timestamp in ms for sync alignment. */
  serverTimeMs: number;
  players: SandboxPlayer[];
  grenades: SandboxGrenade[];
  smokes: SandboxSmoke[];
  infernos: SandboxInferno[];
  tracers: SandboxTracer[];
  bomb: SandboxBomb | null;
  score: MatchScore;
  killFeed?: SandboxKillEvent[];
}

export type Vec3Tuple = [number, number, number];

interface FogLayer {
  enabled: boolean;
  start: number;
  end: number;
  max_opacity: number;
  exponent: number;
  height: Vec3Tuple | null;
  color: Vec3Tuple;
  lod: number;
}

/** Source Z-up, toward the sun. RGB and irradiance are linear, not CSS colors. */
export interface MapLighting {
  colorLut: { size: number; uri: string } | null;
  fog: { gradient: FogLayer | null; cubemap: FogLayer | null; skyTurns: number };
  sunDirection: Vec3Tuple;
  sunColor: Vec3Tuple;
  sunIntensity: number;
  sunShadow: { cast_shadows: boolean; angular_diameter: number; min_roughness: number };
  skyColor: Vec3Tuple;
  groundColor: Vec3Tuple;
  exposure: number;
  exposureParams: { bias_scale: number };
  tonemap: {
    shoulder: number; linear_strength: number; linear_angle: number; toe_strength: number;
    toe_num: number; toe_den: number; white: number; gain: number;
  };
  bloom: {
    threshold: number; threshold_width: number; weights: number[]; tints: Vec3Tuple[];
    blend_mode: number | null; add_strength: number; screen_strength: number; blur_strength: number;
  } | null;
}

export interface MapManifestEntry {
  lighting: MapLighting;
  id: string;
  name: string;
  glbUrl: string;
  sceneRevision: string;
  fileSizeBytes: number;
  boundsMin: Vec3Tuple;
  boundsMax: Vec3Tuple;
  center: Vec3Tuple;
  playableBoundsMin: Vec3Tuple;
  playableBoundsMax: Vec3Tuple;
  floors: Array<{ name: string; minZ: number; maxZ: number }>;
  radarPos?: { posX: number; posY: number; scale: number };
  navMaskUrl?: string;
  navMaskBounds?: [number, number, number, number, number, number];
}

export interface MapManifest {
  coordSystem: string;
  coordinates: string;
  maps: MapManifestEntry[];
}

export const ACTIVE_DUTY_MAPS = [
  { id: 'de_mirage', name: 'Mirage (荒漠迷城)', shortName: 'Mirage' },
  { id: 'de_inferno', name: 'Inferno (炼狱小镇)', shortName: 'Inferno' },
  { id: 'de_nuke', name: 'Nuke (核子危机)', shortName: 'Nuke' },
  { id: 'de_ancient', name: 'Ancient (远古遗迹)', shortName: 'Ancient' },
  { id: 'de_anubis', name: 'Anubis (阿努比斯)', shortName: 'Anubis' },
  { id: 'de_dust2', name: 'Dust II (炙热沙城 II)', shortName: 'Dust II' },
  { id: 'de_cache', name: 'Cache (死城之谜)', shortName: 'Cache' },
] as const;

export const CSTV_SOURCE_PRESETS: Readonly<
  Record<Exclude<CstvSourcePreset, 'custom' | 'demo' | 'none'>, { label: string; url: string }>
> = {
  'singapore-a': {
    label: '新加坡 Major A',
    url: 'https://cstv.fragnet.net/a',
  },
  'singapore-b': {
    label: '新加坡 Major B',
    url: 'https://cstv.fragnet.net/b',
  },
};

export const INITIAL_MATCH_SCORE: MatchScore = {
  ctScore: 0,
  tScore: 0,
  ctName: 'CT',
  tName: 'T',
  roundNumber: 1,
  roundTimeRemainingSec: 115,
  roundPhase: 'warmup',
};
