/*
 * Pure arithmetic behind 回放与热力图: wire records in, `domain/map`
 * presentation models out. Split into cohesive sub-modules under `./replay/*`.
 */

export {
  clampTick,
  frameAtTick,
  frameIndexAtTick,
  normaliseSide,
  replayEventsBetween,
  replayPlayerPov,
  roundBounds,
  sliceReplay,
  type ReplaySlice,
  type TickRange,
} from './replay/slice';

export {
  interpolateDynamicPropState,
  interpolateReplayFrame,
  projectileTrails,
  type ProjectileTrail,
} from './replay/interpolation';

export {
  EVENT_EVIDENCE_KIND,
  FOLLOW_HALF_SPAN,
  LEVEL_HEIGHT,
  LISTED_EVIDENCE_KINDS,
  PATH_SAMPLE_LIMIT,
  bombPhase,
  buildEngagements,
  buildPlayerTracks,
  currentEventId,
  defaultFocusPlayerId,
  heatFloors,
  heatSamplesOf,
  heightLevel,
  pathStride,
  playerFocusBounds,
  playerMarkers,
  replayEventRows,
  roundEvents,
  type BombPhase,
  type EngagementBuild,
  type PlayerMarker,
  type PlayerTracks,
  type ReplayEventRow,
  type RoundEvent,
} from './replay/layers';
