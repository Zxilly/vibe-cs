import type { ReactNode } from 'react';

import type {
  EditorMarker,
  MediaAsset,
  MulticamSyncMethod,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import type { SourceMediaPatch } from '../sourceMediaEditing';

export interface ProjectMediaWorkspaceProps {
  /** Relinking replaces decoded source media without discarding panel view state. */
  readonly previewEpoch?: number;
  readonly simpleMode?: boolean | undefined;
  readonly assets: readonly MediaAsset[];
  readonly timelineTracks: readonly TimelineTrack[];
  readonly deliveryStateByClipId?: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly projectFps: number;
  readonly selectedTimelineClipId: string | null;
  readonly matchedSourceFrame: { readonly clipId: string; readonly sourceTime: number } | null;
  readonly pending: boolean;
  readonly busy: boolean;
  readonly canEditAsset: (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => boolean;
  readonly sourcePatchTargets: (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => ProjectSourcePatchTargets;
  readonly importAvailable: boolean;
  readonly relinkAvailable: boolean;
  readonly importing: boolean;
  readonly sourceActive: boolean;
  readonly onShowSource: () => void;
  readonly children: (panels: { readonly project: ReactNode; readonly source: ReactNode }) => ReactNode;
  readonly onCreateFromDemo: () => void;
  readonly onSelectTimelineClip: (clipId: string, startSeconds: number) => void;
  /** Not consumed: the media library no longer offers per-clip recording. Remove once the page caller stops passing it. */
  readonly onImport: () => void;
  readonly onImportPaths?: ((paths: readonly string[]) => void) | undefined;
  readonly onInsert: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onOverwrite: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly canReplace: (asset: MediaAsset, sourceRange: ProjectSourceRange) => boolean;
  readonly onReplace: (asset: MediaAsset, sourceRange: ProjectSourceRange) => void;
  readonly onRelink: (asset: MediaAsset) => void;
  readonly onDelete: (asset: MediaAsset) => void | Promise<unknown>;
  readonly onReplaceAssetMarkers: (asset: MediaAsset, markers: readonly EditorMarker[]) => void;
  readonly proxiesEnabled: boolean;
  readonly generatingProxyAssetId: string | null;
  readonly proxyCleanupBusy: boolean;
  readonly sequenceMarkerCount: number;
  readonly onGenerateProxy: (asset: MediaAsset) => void;
  readonly onToggleProxies: () => void;
  readonly onCleanupProxies: () => void;
  readonly onAutomateToSequence: (request: AutomateToSequenceRequest) => void;
  readonly onCreateMulticam: (request: CreateMulticamRequest) => void;
}

export interface AutomateToSequenceRequest {
  readonly assets: readonly MediaAsset[];
  readonly placement: 'sequential' | 'markers';
  readonly method: 'insert' | 'overwrite';
  readonly applyDefaultTransitions: boolean;
}

export interface CreateMulticamRequest {
  readonly assets: readonly MediaAsset[];
  readonly syncMethod: MulticamSyncMethod;
  readonly markerLabel: string | null;
  readonly switchAudio: boolean;
}

export interface ProjectSourceRange {
  readonly sourceIn: number;
  readonly sourceOut: number;
}

export type ProjectSourcePatch = SourceMediaPatch;

export interface ProjectSourcePatchTargets {
  readonly video: string | null;
  readonly audio: string | null;
}

export type MediaStateFilter = 'all' | 'used' | 'planned' | 'recorded' | 'imported';
export type ProjectMediaView = 'list' | 'icon';
export const EMPTY_DELIVERY_STATES = new Map<string, TimelineClipMaterializationState>();

export type ProjectMediaItem = {
  readonly key: string;
  readonly name: string;
  readonly durationSeconds: number | null;
  readonly kind: 'video' | 'audio';
  readonly state: 'planned' | 'recorded' | 'stale' | 'imported';
  readonly previewAssetId: string | null;
  readonly isStillImage: boolean;
  readonly timelineClip: TimelineClip | null;
  readonly sourceAsset: MediaAsset | null;
};
