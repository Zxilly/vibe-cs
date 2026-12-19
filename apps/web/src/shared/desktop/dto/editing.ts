/* ── canonical project editing ───────────────────────────────────────────── */

export type { Project } from '../generated/Project';
export type { CameraPreview } from '../generated/CameraPreview';
export type { CameraPoseDiagnostic } from '../generated/CameraPoseDiagnostic';
export type { CameraSample } from '../generated/CameraSample';
export type { CameraIssueInterval } from '../generated/CameraIssueInterval';
export type { ProjectCameraPreviewResponse } from '../generated/ProjectCameraPreviewResponse';
export type { EditingDocument } from '../generated/EditingDocument';
export type { TimelineTrack } from '../generated/TimelineTrack';
export type { TimelineClip } from '../generated/TimelineClip';
export type { EditorTransition } from '../generated/EditorTransition';
export type { EditorTransitionKind } from '../generated/EditorTransitionKind';
export type { TimelinePlacement } from '../generated/TimelinePlacement';
export type { TimelineClipMaterial } from '../generated/TimelineClipMaterial';
export type { TimelineClipMaterializationState } from '../generated/TimelineClipMaterializationState';
export type { CaptureIntent } from '../generated/CaptureIntent';
export type { ProjectPatch } from '../generated/ProjectPatch';
export type { ProjectPatchScope } from '../generated/ProjectPatchScope';
export type { ProjectEditOperation } from '../generated/ProjectEditOperation';
export type { ProjectChangeGroup } from '../generated/ProjectChangeGroup';
export type { CreateProjectRequest } from '../generated/CreateProjectRequest';
export type { ProjectPatchResult } from '../generated/ProjectPatchResult';
export type { ProjectDeliveryBlocker } from '../generated/ProjectDeliveryBlocker';
export type { ProjectDeliveryGate } from '../generated/ProjectDeliveryGate';

/* ── recording ────────────────────────────────────────────────────────────── */

export type { HlaeCameraStyle } from '../generated/HlaeCameraStyle';
export type { FreeCameraInterpolation } from '../generated/FreeCameraInterpolation';
export type { FreeCameraKey } from '../generated/FreeCameraKey';
export type { RecordingVoicePolicy } from '../generated/RecordingVoicePolicy';
export type { RecordingExecutionResponse } from '../generated/RecordingExecutionResponse';
export type { RecordingJob } from '../generated/RecordingJob';

/* ── media, sequences, outputs ────────────────────────────────────────────── */

export type { WaveformResponse } from '../generated/WaveformResponse';
export type { ExportJobRecord } from '../generated/ExportJobRecord';
export type { PendingExportChain } from '../generated/PendingExportChain';
export type { ProjectRenderPreviewCleanup } from '../generated/ProjectRenderPreviewCleanup';
export type { CreateNestedSequenceRequest } from '../generated/CreateNestedSequenceRequest';
export type { CreateNestedSequenceResponse } from '../generated/CreateNestedSequenceResponse';
export type { NestedSequenceMedia } from '../generated/NestedSequenceMedia';
export type { RefreshNestedSequenceResponse } from '../generated/RefreshNestedSequenceResponse';
export type { CreateMulticamRequest } from '../generated/CreateMulticamRequest';
export type { MulticamEditResponse } from '../generated/MulticamEditResponse';
export type { MulticamSyncMethod } from '../generated/MulticamSyncMethod';

export type { OutputKind } from '../generated/OutputKind';
export type { OutputAvailability } from '../generated/OutputAvailability';
export type { OutputItemDto as OutputItem } from '../generated/OutputItemDto';
export type { OutputMediaInfo } from '../generated/OutputMediaInfo';
export type { OutputListQuery as OutputQuery } from '../generated/OutputListQuery';
export type { OutputPageDto as OutputPage } from '../generated/OutputPageDto';
export type { DeleteOutputResult } from '../generated/DeleteOutputResult';
export type { CleanupMissingResponse as CleanupMissingOutputsResult } from '../generated/CleanupMissingResponse';
export type { CleanupStagedResponse as CleanupStagedOutputsResult } from '../generated/CleanupStagedResponse';
export type { RecoveryScanResponse as RecoveryScan } from '../generated/RecoveryScanResponse';

export type { TextStyle } from '../generated/TextStyle';
export type { EditorEffect } from '../generated/EditorEffect';
export type { EditorKeyframeProperty } from '../generated/EditorKeyframeProperty';
export type { EditorKeyframeInterpolation } from '../generated/EditorKeyframeInterpolation';
export type { EditorKeyframe } from '../generated/EditorKeyframe';
export type { EditorSpeedSegment } from '../generated/EditorSpeedSegment';
export type { EditorMarker } from '../generated/EditorMarker';

export type { MediaAsset } from '../generated/MediaAsset';
export type { ProxyCleanupResponse as MediaProxyCleanup } from '../generated/ProxyCleanupResponse';
