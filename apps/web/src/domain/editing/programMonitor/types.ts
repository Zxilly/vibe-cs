import type { TimelineTimeDisplayMode } from '../../../design/timeline';
import type {
  ExportJobRecord,
  MediaAsset,
  NestedSequenceMedia,
  Project,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../timelineInteraction';

export interface PreviewMedia {
  readonly clip: TimelineClip;
  readonly src: string;
}

export interface StoryPreviewMedia extends PreviewMedia {
  readonly mediaKey: string;
  readonly desired: boolean;
}

export interface OverlayPreviewMedia extends PreviewMedia {
  readonly track: TimelineTrack;
}

export interface ImagePreviewMedia extends PreviewMedia {
  readonly trackId: string;
  readonly layer: number;
}

export interface PreviewReadiness {
  readonly previewKey: string;
  readonly readyKeys: ReadonlySet<string>;
}

export interface ProgramTextOverlay {
  readonly clip: TimelineClip;
  readonly text: NonNullable<TimelineClip['text']>;
  readonly x: number;
  readonly y: number;
  readonly opacity: number;
  readonly layer: number;
}

export type PreviewPoolRole = 'program' | 'trim';
export type PreviewSlot = 'left' | 'right' | 'slide-previous' | 'slide-in' | 'slide-out' | 'slide-next';
export type ProgramSourceStatusKind = 'planned-preview' | 'planned' | 'stale' | 'rendered-preview' | 'recorded';

export const EMPTY_DELIVERY_STATES = new Map<string, TimelineClipMaterializationState>();
export const EMPTY_MEDIA_ASSETS = new Map<string, MediaAsset>();
export const EMPTY_NESTED_SEQUENCE_MEDIA = new Map<string, NestedSequenceMedia>();
export const EMPTY_RENDER_PREVIEWS: readonly ExportJobRecord[] = [];
export const EMPTY_CLIPS: readonly TimelineClip[] = [];

export interface TimelineProgramMonitorProps {
  readonly showHeader?: boolean;
  readonly simpleMode?: boolean | undefined;
  readonly project: Project;
  readonly deliveryStateByClipId?: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly mediaAssetsById?: ReadonlyMap<string, MediaAsset>;
  readonly useMediaProxies?: boolean;
  readonly renderPreviews?: readonly ExportJobRecord[];
  readonly nestedSequenceMediaByClipId?: ReadonlyMap<string, NestedSequenceMedia>;
  readonly timelineTimeSeconds: number;
  readonly seekRevision?: number;
  /** The Timeline footer's TC / frames choice; the transport readout prints the same form. */
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly selectedClipId: string | null;
  readonly readOnly: boolean;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly loopEnabled?: boolean;
  readonly rollingPreview: TimelineRollingPreview | null;
  readonly slidePreview: TimelineSlidePreview | null;
  readonly playbackRange: { readonly start: number; readonly end: number } | null;
  readonly onTogglePlayback: () => void;
  readonly onToggleLoop?: (() => void) | undefined;
  readonly onPlaybackRateChange?: ((rate: number) => void) | undefined;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onStepFrame: (direction: -1 | 1) => void;
  readonly onTimelineTimeChange: (seconds: number, source?: 'playback') => void;
  readonly onPlaybackEnd: () => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly multicamSwitchPending?: boolean;
  readonly onSwitchMulticamAngle?: ((groupId: string, angle: number, time: number) => void) | undefined;
}
