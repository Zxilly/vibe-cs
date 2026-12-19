import type { ReactNode } from 'react';
import type {
  EditingDocument,
  EditorMarker,
  ExportJobRecord,
  NestedSequenceMedia,
  ProjectChangeGroup,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import type { AgentCursorSummary } from '../agentPanel/types';
import type { TimelineTimeDisplayMode } from '../../../design/timeline/timelineTimecode';
import type { TimelineThumbnailMode } from '../timelineFilmstripGeometry';
import type { TimelineGap } from '../timelineGaps';
import type { TimelineCrossTrackMovePlan } from '../timelineEditing';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../timelineInteraction';
import type { ProjectMediaDragPayload } from '../mediaDrag';

export interface SelectedTimelineTransition {
  readonly trackId: string;
  readonly clipId: string;
  readonly channel: 'video' | 'audio';
  readonly edge: 'in' | 'out';
}

export interface SelectedTimelineGap extends TimelineGap {
  readonly trackId: string;
}

export interface TimelineDisplaySettings {
  readonly names: boolean;
  readonly thumbnailMode: TimelineThumbnailMode;
  readonly waveforms: boolean;
  readonly keyframes: boolean;
  readonly repeatedFrames: boolean;
  readonly throughEdits: boolean;
}

export interface TimelineMediaDrop {
  readonly assetId: string;
  /** `null` when dropped onto empty timeline space below existing tracks to auto-create a matching track. */
  readonly trackId: string | null;
  readonly timeSeconds: number;
  readonly mode: 'insert' | 'overwrite';
}

export interface ProjectTimelineProps {
  readonly docked?: boolean;
  readonly simpleMode?: boolean | undefined;
  readonly agentCursor?: AgentCursorSummary | null | undefined;
  readonly project: ProjectTimelineProject;
  readonly evidence: ProjectTimelineEvidence;
  readonly selection: ProjectTimelineSelection;
  readonly transport: ProjectTimelineTransport;
  readonly editing: ProjectTimelineEditing;
  readonly services: ProjectTimelineServices;
  readonly history: ProjectTimelineHistory;
}

export interface ProjectTimelineProject {
  readonly id: string;
  readonly revision: number;
  readonly document: EditingDocument;
  readonly readOnly: boolean;
}

export interface ProjectTimelineEvidence {
  readonly deliveryStateByClipId?: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly sourceMarkersByAssetId?: ReadonlyMap<string, readonly EditorMarker[]>;
  readonly renderPreviews?: readonly ExportJobRecord[];
  readonly renderPreviewPending?: boolean;
  readonly nestedSequenceMediaByClipId?: ReadonlyMap<string, NestedSequenceMedia>;
  readonly nestedSequencePending?: boolean;
  readonly reviewGroup: ProjectChangeGroup | null;
}

export interface ProjectTimelineSelection {
  readonly selectedClipId: string | null;
  readonly selectedClipIds: readonly string[];
  readonly targetTrackId: string | null;
  readonly targetTrackIds: readonly string[];
  readonly syncLockedTrackIds: readonly string[];
  readonly linkedSelectionEnabled: boolean;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onPromoteClip: (clipId: string) => void;
  readonly onTargetTrack: (trackId: string, kind: TimelineTrack['kind']) => void;
  readonly onToggleSyncLock: (trackId: string, kind: TimelineTrack['kind'], allOfKind: boolean) => void;
  readonly onToggleLinkedSelection: () => void;
  readonly onInspectClip: (clipId: string) => void;
  readonly onMatchFrame: (clipId: string, sourceTime: number) => void;
}

export interface ProjectTimelineTransport {
  readonly timelineTimeSeconds: number;
  /** How the playhead is printed — shared with the Program Monitor so both read the same number. */
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly onTimeDisplayModeChange: (mode: TimelineTimeDisplayMode) => void;
  readonly rangeInSeconds: number | null;
  readonly rangeOutSeconds: number | null;
  readonly playing: boolean;
  readonly loopPlaybackEnabled: boolean;
  readonly snapEnabled?: boolean;
  readonly onSeek: (seconds: number) => void;
  readonly onRangeChange: (rangeInSeconds: number | null, rangeOutSeconds: number | null) => void;
  readonly onTogglePlayback: () => void;
  readonly onToggleLoopPlayback: () => void;
  readonly onToggleSnap?: () => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
}

export interface ProjectTimelineEditing {
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly onReplaceTrack: (track: TimelineTrack) => void;
  readonly onReplaceTrackClips: (trackId: string, clips: readonly TimelineClip[]) => void;
  readonly onReplaceTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    markers?: readonly EditorMarker[],
  ) => void;
  readonly onApplyCrossTrackMove: (plan: TimelineCrossTrackMovePlan) => void;
  readonly onReplaceClips: (clips: readonly TimelineClip[], intent: 'link' | 'group') => void;
  readonly onPreviewClips: (clips: readonly TimelineClip[]) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onPreviewSlideEdit: (preview: TimelineSlidePreview | null) => void;
  readonly onTrimPlaybackRangeChange: (range: { readonly start: number; readonly end: number } | null) => void;
  readonly onInsertTrack: (track: TimelineTrack, index: number) => void;
  readonly onRemoveTrack: (trackId: string) => void;
  readonly onReorderTracks: (trackIds: readonly string[]) => void;
  readonly onReplaceMarkers: (markers: readonly EditorMarker[]) => void;
  readonly onReplaceSettings: (settings: EditingDocument['settings']) => void;
  readonly onDropMediaAsset: (drop: TimelineMediaDrop) => void;
}

export interface ProjectTimelineServices {
  readonly onRenderPreview?: ((start: number, end: number) => void) | undefined;
  readonly onClearRenderPreviews?: (() => void) | undefined;
  readonly onCreateNestedSequence?: ((clipIds: readonly string[], name: string) => void) | undefined;
  readonly onOpenNestedSequence?: ((projectId: string) => void) | undefined;
  readonly onRefreshNestedSequence?: ((clipId: string) => void) | undefined;
}

export interface ProjectTimelineHistory {
  readonly canRevertReview: boolean;
  readonly onRevertReview: () => void;
  readonly canUndo: boolean;
  readonly onUndo: () => void;
  readonly canRedo: boolean;
  readonly onRedo: () => void;
}

export interface RenderedTrack {
  readonly id: string;
  readonly kind: 'video' | 'audio' | 'text' | 'caption';
  readonly targetLabel: string;
  readonly label: string;
  readonly ariaLabel: string;
  readonly clips: readonly TimelineClip[];
  readonly controls: 'video' | 'audio' | 'text' | 'caption' | 'none';
  readonly icon: ReactNode;
  readonly track: TimelineTrack;
  readonly derivedAudio: boolean;
}

export interface TimelineSnapPoint {
  readonly time: number;
  readonly clipId: string | null;
}

export interface RollingEditPoint {
  readonly left: TimelineClip;
  readonly right: TimelineClip;
}

export interface SlideEditTriple {
  readonly previous: TimelineClip;
  readonly clip: TimelineClip;
  readonly next: TimelineClip;
}

export interface TrimModeEdit {
  readonly trackId: string;
  readonly leftClipId: string;
  readonly rightClipId: string;
  readonly editTime: number;
}

export interface TimelineTextDraft {
  readonly kind: 'text' | 'caption';
  readonly start: number;
  readonly maximumDuration: number;
  readonly content: string;
  readonly duration: number;
}

export type PendingDestructiveAction =
  | { readonly kind: 'remove_track'; readonly track: TimelineTrack }
  | { readonly kind: 'clear_render_previews'; readonly count: number };

export interface ClipContextMenuState {
  readonly clipId: string;
  readonly x: number;
  readonly y: number;
}

export interface TimelineMediaDropPreview extends ProjectMediaDragPayload {
  readonly trackId: string | null;
  readonly timeSeconds: number;
  readonly mode: 'insert' | 'overwrite';
}

export type TimelineClipReplaceMode =
  | 'move'
  | 'start'
  | 'end'
  | 'ripple_start'
  | 'ripple_end'
  | 'slip'
  | 'slide'
  | 'rate_start'
  | 'rate_end'
  | 'volume'
  | 'transition'
  | 'speed_remap'
  | 'keyframes';

export const MIN_TRACK_HEIGHT = 32;
export const MAX_TRACK_HEIGHT = 180;
export const EMPTY_DELIVERY_STATES = new Map<string, TimelineClipMaterializationState>();
export const EMPTY_SOURCE_MARKERS = new Map<string, readonly EditorMarker[]>();
export const EMPTY_NESTED_SEQUENCE_MEDIA = new Map<string, NestedSequenceMedia>();
export const NO_RENDER_PREVIEWS: readonly ExportJobRecord[] = [];
export const NO_CLIPS: readonly TimelineClip[] = [];
