import { createContext, use, type ReactNode } from 'react';

import { commands } from '../shared/desktop/client';

export type DesktopClient = Pick<
  typeof commands,
  | 'listDemos'
  | 'listDemoMapNames'
  | 'exportDemos'
  | 'getDemo'
  | 'getDemoMetadata'
  | 'getDemoWatchStatus'
  | 'listReviewTags'
  | 'importDemoPaths'
  | 'rescanDemoWatch'
  | 'updateDemo'
  | 'updateDemoMetadataBatch'
  | 'deleteDemo'
  | 'createReviewTag'
  | 'playDemo'
  | 'stopPlayback'
  | 'listCosmeticPlans'
  | 'rewriteCosmetics'
  // match history
  | 'listMatchHistory'
  | 'syncMatchHistory'
  | 'listActiveMatchDownloadJobs'
  | 'downloadMatchDemo'
  | 'cancelMatchDownload'
  // players
  | 'listPlayers'
  | 'getPlayer'
  | 'listPlayerMatches'
  | 'listPlayerMaps'
  | 'getPlayerHeatmap'
  // tasks
  | 'listActivities'
  | 'getActivity'
  | 'getExportJob'
  | 'getAnalysisRun'
  | 'getActiveAnalysisRun'
  | 'cancelRecordingJob'
  | 'cancelExportJob'
  | 'cancelAnalysisRun'
  | 'dismissActivity'
  | 'clearActivities'
  | 'startAnalysisRun'
  // outputs
  | 'listOutputs'
  | 'deleteOutput'
  | 'cleanupMissingOutputs'
  | 'cleanupStagedOutputs'
  | 'scanRecoveryOutputs'
  // config & diagnostics
  | 'getConfig'
  | 'updateConfig'
  | 'quickCheck'
  | 'storageStatus'
  | 'getHlaeStatus'
  | 'mapGeometryCache'
  | 'clearMapGeometryCache'
  | 'runtimeState'
  | 'exportDiagnostics'
  | 'testLlm'
  // media assets
  | 'listMediaAssets'
  | 'importMediaAsset'
  | 'relinkMediaAsset'
  | 'deleteMediaAsset'
  | 'replaceMediaAssetMarkers'
  | 'generateMediaProxy'
  | 'cleanupMediaProxies'
  | 'getAssetWaveform'
  // match workspace
  | 'getAnalysis'
  | 'getHeatmap'
  | 'getRadarOverview'
  | 'getHudIcons'
  | 'getTimelineEvents'
  | 'getDemoPreviewThumbnail'
  | 'getReplayBinary'
  | 'getRoundReviewMetadata'
  | 'updateRoundReviewMetadata'
  | 'reviewDemo'
  // Agent sessions & chat
  | 'listAgentSessions'
  | 'createAgentSession'
  | 'getAgentSession'
  | 'appendAgentSessionEntry'
  | 'clearAgentSessions'
  | 'agentStatus'
  | 'streamAgentChat'
  | 'cancelAgentChat'
  // Canonical Project editing
  | 'listProjects'
  | 'getProject'
  | 'getProjectDeliveryGate'
  | 'getProjectCameraPreview'
  | 'createProject'
  | 'deleteProject'
  | 'startProjectRecording'
  | 'exportProject'
  | 'listProjectExportChains'
  | 'cancelProjectExportChain'
  | 'listProjectRenderPreviews'
  | 'renderProjectPreview'
  | 'clearProjectRenderPreviews'
  | 'listNestedSequenceMedia'
  | 'createNestedSequence'
  | 'refreshNestedSequence'
  | 'createMulticam'
  | 'switchMulticamAngle'
  | 'applyProjectPatch'
  | 'listProjectChangeGroups'
  | 'revertProjectChangeGroup'
>;

export type DesktopClientStub = Partial<DesktopClient>;

const DesktopClientContext = createContext<DesktopClient>(commands);

export interface DesktopClientProviderProps {
  client: DesktopClient;
  children: ReactNode;
}

export function DesktopClientProvider({ client, children }: DesktopClientProviderProps) {
  return <DesktopClientContext.Provider value={client}>{children}</DesktopClientContext.Provider>;
}

export function useDesktopClient(): DesktopClient {
  return use(DesktopClientContext);
}
