/* ── canonical project editing ───────────────────────────────────────────── */

export type { Project } from '../generated/Project';
export type { CameraPreview } from '../generated/CameraPreview';
export type { CameraPlan } from '../generated/CameraPlan';
export type { CameraPoseDiagnostic } from '../generated/CameraPoseDiagnostic';
export type { CameraReplaySource } from '../generated/CameraReplaySource';
export type { CameraSample } from '../generated/CameraSample';
export type { CameraInspection } from '../generated/CameraInspection';
export type { CameraIssueInterval } from '../generated/CameraIssueInterval';
export type { CameraIssueKind } from '../generated/CameraIssueKind';
export type { ProjectCameraPreviewResponse } from '../generated/ProjectCameraPreviewResponse';
export type { EditingDocument } from '../generated/EditingDocument';
export type { TimelineTrack } from '../generated/TimelineTrack';
export type { TimelineClip } from '../generated/TimelineClip';
export type { TimelineClipTransitions } from '../generated/TimelineClipTransitions';
export type { EditorTransition } from '../generated/EditorTransition';
export type { EditorTransitionKind } from '../generated/EditorTransitionKind';
export type { TimelinePlacement } from '../generated/TimelinePlacement';
export type { TimelineClipMaterial } from '../generated/TimelineClipMaterial';
export type { TimelineClipMaterializationState } from '../generated/TimelineClipMaterializationState';
export type { CaptureIntent } from '../generated/CaptureIntent';
export type { ProjectPatch } from '../generated/ProjectPatch';
export type { ProjectPatchScope } from '../generated/ProjectPatchScope';
export type { ProjectEditOperation } from '../generated/ProjectEditOperation';
export type { ProjectChangeAuthor } from '../generated/ProjectChangeAuthor';
export type { ProjectChangeGroup } from '../generated/ProjectChangeGroup';
export type { ProjectChangeGroupStatus } from '../generated/ProjectChangeGroupStatus';
export type { ProjectEditLease } from '../generated/ProjectEditLease';
export type { CreateProjectRequest } from '../generated/CreateProjectRequest';
export type { ProjectPatchResult } from '../generated/ProjectPatchResult';
export type { ProjectDeliveryBlocker } from '../generated/ProjectDeliveryBlocker';
export type { ProjectDeliveryGate } from '../generated/ProjectDeliveryGate';
export type { RevertProjectChangeGroupRequest } from '../generated/RevertProjectChangeGroupRequest';

/* ── recording ────────────────────────────────────────────────────────────── */

export type { HlaeCameraStyle } from '../generated/HlaeCameraStyle';
export type { FreeCameraInterpolation } from '../generated/FreeCameraInterpolation';
export type { FreeCameraKey } from '../generated/FreeCameraKey';
export type { RecordingVoicePolicy } from '../generated/RecordingVoicePolicy';
export type { RecordingPresentation } from '../generated/RecordingPresentation';

/**
 * One shot of a recording plan.
 *
 * `id` is nullable: Rust holds `Option<Uuid>` and
 * `RecordingJob::retryable_suffix` reasons explicitly about the `None` case
 * ("published recording request has no durable identity").
 */
export type { RecordingRequest } from '../generated/RecordingRequest';
export type { RecordingPlanResponse } from '../generated/RecordingPlanResponse';
export type { DirectorShotKind } from '../generated/DirectorShotKind';
export type { DirectorShot } from '../generated/DirectorShot';
export type { DirectorPlan } from '../generated/DirectorPlan';

export type { JobStatus } from '../generated/JobStatus';
export type { RecordingExecutionResponse } from '../generated/RecordingExecutionResponse';

/** The domain record a recording job produces. Application's list DTO adds
 * `map_name` and `stream_url` on top of it — that one is `RecordedClipRecord`. */
export type { RecordedClip as RecordingJobOutput } from '../generated/RecordedClip';
export type { RecordingJob } from '../generated/RecordingJob';

/* ── the HLAE camera plan ─────────────────────────────────────────────────── */

/*
 * The whole camera-plan subtree, which the mirror used to type away as
 * `unknown`. Every per-frame coordinate an HLAE proposal preview carries is
 * described here. Note the spelling: this subtree is camelCase on the wire
 * while every REST DTO around it is snake_case.
 */
export type { HlaePlan } from '../generated/HlaePlan';
export type { HlaePlanMode } from '../generated/HlaePlanMode';
export type { CaptureSettings } from '../generated/CaptureSettings';
export type { CaptureLayers } from '../generated/CaptureLayers';
export type { HlaeScenePresentation } from '../generated/HlaeScenePresentation';
export type { HlaeRadarVisibility } from '../generated/HlaeRadarVisibility';
export type { HlaeHudVisibility } from '../generated/HlaeHudVisibility';
export type { HlaeVoicePolicy } from '../generated/HlaeVoicePolicy';
export type { CameraShot } from '../generated/CameraShot';
export type { CameraKeyframe } from '../generated/CameraKeyframe';
export type { CameraPosition } from '../generated/CameraPosition';
export type { CameraRotation } from '../generated/CameraRotation';
export type { PositionInterpolation } from '../generated/PositionInterpolation';
export type { RotationInterpolation } from '../generated/RotationInterpolation';
export type { CompiledHlaePlan } from '../generated/CompiledHlaePlan';
export type { GeneratedArtifact } from '../generated/GeneratedArtifact';
export type { HlaeNotice } from '../generated/HlaeNotice';
export type { HlaeNoticeCode } from '../generated/HlaeNoticeCode';

/* ── recorded clips, montage, editor, outputs ─────────────────────────────── */

/** The media-route clip row: domain's `RecordedClip` plus `map_name` and the
 * service-owned `stream_url`. */
export type { RecordedClipDto as RecordedClipRecord } from '../generated/RecordedClipDto';

export type { WaveformResponse } from '../generated/WaveformResponse';
export type { ExportJob } from '../generated/ExportJob';
export type { ExportJobRecord } from '../generated/ExportJobRecord';
export type { PendingExportChain } from '../generated/PendingExportChain';
export type { PendingExportChainStatus } from '../generated/PendingExportChainStatus';
export type { ProjectRenderPreviewCleanup } from '../generated/ProjectRenderPreviewCleanup';
export type { CreateNestedSequenceRequest } from '../generated/CreateNestedSequenceRequest';
export type { CreateNestedSequenceResponse } from '../generated/CreateNestedSequenceResponse';
export type { NestedSequenceMedia } from '../generated/NestedSequenceMedia';
export type { NestedSequenceMediaStatus } from '../generated/NestedSequenceMediaStatus';
export type { RefreshNestedSequenceRequest } from '../generated/RefreshNestedSequenceRequest';
export type { RefreshNestedSequenceResponse } from '../generated/RefreshNestedSequenceResponse';
export type { CreateMulticamRequest } from '../generated/CreateMulticamRequest';
export type { MulticamEditResponse } from '../generated/MulticamEditResponse';
export type { MulticamSyncMethod } from '../generated/MulticamSyncMethod';
export type { SwitchMulticamAngleRequest } from '../generated/SwitchMulticamAngleRequest';

export type { OutputKind } from '../generated/OutputKind';
export type { OutputAvailability } from '../generated/OutputAvailability';
export type { OutputItemDto as OutputItem } from '../generated/OutputItemDto';
export type { OutputMediaInfo } from '../generated/OutputMediaInfo';
export type { OutputListQuery as OutputQuery } from '../generated/OutputListQuery';
export type { OutputPageDto as OutputPage } from '../generated/OutputPageDto';
export type { DeleteOutputResult } from '../generated/DeleteOutputResult';
export type { OutputReference } from '../generated/OutputReference';
export type { BatchDeleteItemResult } from '../generated/BatchDeleteItemResult';
export type { BatchDeleteResponse as BatchDeleteOutputResult } from '../generated/BatchDeleteResponse';
export type { CleanupMissingResponse as CleanupMissingOutputsResult } from '../generated/CleanupMissingResponse';
export type { CleanupStagedResponse as CleanupStagedOutputsResult } from '../generated/CleanupStagedResponse';
export type { RecoveryScanResponse as RecoveryScan } from '../generated/RecoveryScanResponse';

export type { Transform } from '../generated/Transform';
export type { TextStyle } from '../generated/TextStyle';
export type { EditorEffect } from '../generated/EditorEffect';
export type { EditorKeyframeProperty } from '../generated/EditorKeyframeProperty';
export type { EditorKeyframeInterpolation } from '../generated/EditorKeyframeInterpolation';
export type { EditorKeyframe } from '../generated/EditorKeyframe';
export type { EditorSpeedSegment } from '../generated/EditorSpeedSegment';
export type { TrackKind } from '../generated/TrackKind';
export type { EditorMarker } from '../generated/EditorMarker';

export type { MediaProxyStatus } from '../generated/MediaProxyStatus';
export type { MediaMetadataStatus } from '../generated/MediaMetadataStatus';
export type { MediaAsset } from '../generated/MediaAsset';
export type { ProxyCleanupResponse as MediaProxyCleanup } from '../generated/ProxyCleanupResponse';

/* ── audio intelligence ───────────────────────────────────────────────────── */

export type { AudioBeat } from '../generated/AudioBeat';
export type { AudioOnset } from '../generated/AudioOnset';
export type { AudioEnergyPoint } from '../generated/AudioEnergyPoint';
export type { AudioSection } from '../generated/AudioSection';
export type { AudioAnalysis } from '../generated/AudioAnalysis';
export type { AudioAnalysisOptions } from '../generated/AudioAnalysisOptions';
export type { BeatAlignmentClip } from '../generated/BeatAlignmentClip';
export type { BeatAlignmentOptions } from '../generated/BeatAlignmentOptions';
export type { BeatAlignmentRequest } from '../generated/BeatAlignmentRequest';
export type { BeatAlignedClip } from '../generated/BeatAlignedClip';

/**
 * A beat-alignment draft.
 *
 * `advisory_only` is `boolean` rather than the literal `true` the mirror
 * asserted: `apply_beat_alignment_draft` rejects `false` at runtime, and that
 * is where the constraint lives.
 */
export type { BeatAlignmentDraft } from '../generated/BeatAlignmentDraft';
