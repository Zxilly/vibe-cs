export { MatchContextBar, type FocusedPlayer, type MatchContextBarProps } from './MatchContextBar';
export { Scoreboard, type ScoreboardProps, type ScoreboardSize } from './Scoreboard';
export { RoundTimeline, type RoundTimelineProps } from './RoundTimeline';
export { EvidenceRow, type EvidenceDensity, type EvidenceRowProps } from './EvidenceRow';
export {
  HighlightRow,
  HighlightRowSkeleton,
  type HighlightDensity,
  type HighlightRowProps,
} from './HighlightRow';

export {
  EVIDENCE_KIND,
  HIGHLIGHT_KIND,
  HIGHLIGHT_KINDS,
  KEY_ROUND,
  normaliseRoundEndReason,
  ROUND_END_REASON,
  ROUND_END_REASONS,
  TEAM_SIDE,
  type EvidenceKind,
  type EvidenceKindMeta,
  type HighlightKind,
  type HighlightKindMeta,
  type RoundEndReason,
  type RoundEndReasonMeta,
  type RoundWinner,
  type TeamSide,
  type TeamSideMeta,
} from './matchEnums';

export {
  CS2_TICK_RATE,
  formatSeconds,
  formatTickClock,
  formatTickRangeSeconds,
  formatTickTimecode,
  resolveTickRate,
  tickRangeSeconds,
  tickToSeconds,
  TICK_GROUP_SEPARATOR,
} from './matchTime';

export { formatWeaponName } from './weaponNames';

export {
  planRoundStrip,
  ROUND_CELL_GAP_PX,
  ROUND_CELL_LABEL_MIN_PX,
  ROUND_CELL_MIN_PX,
  ROUND_STRIP_NARROW_WIDTH_PX,
  type RoundStripPlan,
  type RoundStripPlanInput,
} from './roundTimelineLayout';

export { killMarks } from './killMarks';

export type {
  EvidenceAnnotation,
  EvidenceItem,
  KillFeed,
  KillMark,
  HighlightCandidate,
  LoadFailure,
  MatchIdentity,
  MatchPeriod,
  RoundSummary,
  TeamScore,
} from './types';
