import { t } from '@lingui/core/macro';
import { useCallback } from 'react';

import {
  useDeleteDemos,
  useLaunchDemoPlayback,
  useRewriteDemoCosmeticsFromPlan,
  useStopDemoPlayback,
} from '../../data/demos';
import { useDeleteMediaAsset } from '../../data/mediaAssets';
import { useDeleteOutput } from '../../data/outputs';
import { useDeleteProject } from '../../data/projects';
import { toast } from '../../design/feedback';
import type { AppExternalExecutionConfirmation } from '../editing/agentPanel/types';

export function useExternalConfirmationExecutor(options: {
  readonly currentProjectId?: string | null | undefined;
  readonly onDeletedCurrentProject?: (() => void) | undefined;
} = {}) {
  const deleteProject = useDeleteProject();
  const deleteDemos = useDeleteDemos();
  const deleteOutput = useDeleteOutput();
  const deleteMediaAsset = useDeleteMediaAsset();
  const launchPlayback = useLaunchDemoPlayback();
  const stopPlayback = useStopDemoPlayback();
  const rewriteCosmetics = useRewriteDemoCosmeticsFromPlan();

  const pending =
    deleteProject.isPending
    || deleteDemos.isPending
    || deleteOutput.isPending
    || deleteMediaAsset.isPending
    || launchPlayback.isPending
    || stopPlayback.isPending
    || rewriteCosmetics.isPending;

  const execute = useCallback(
    async (confirmation: AppExternalExecutionConfirmation): Promise<string> => {
      switch (confirmation.action) {
        case 'delete_project': {
          const targetId = confirmation.projectId ?? options.currentProjectId ?? null;
          if (targetId === null || targetId === '') {
            throw new Error(t`缺少要移除的作品标识。`);
          }
          await deleteProject.mutateAsync(targetId);
          toast.success(t`已移除作品`);
          if (options.currentProjectId === targetId) {
            options.onDeletedCurrentProject?.();
          }
          return t`你已确认并移除了该作品。`;
        }
        case 'delete_demo': {
          if (confirmation.demoId === undefined || confirmation.demoId === '') {
            throw new Error(t`缺少要移除的 Demo 标识。`);
          }
          await deleteDemos.mutateAsync([confirmation.demoId]);
          toast.success(t`已移除 Demo 记录`);
          return t`你已确认并移除了该场 Demo 记录。`;
        }
        case 'delete_output': {
          if (confirmation.outputKind === undefined || confirmation.outputId === undefined) {
            throw new Error(t`缺少成品文件类型或标识。`);
          }
          await deleteOutput.mutateAsync({
            kind: confirmation.outputKind,
            id: confirmation.outputId,
          });
          toast.success(t`已移除成品文件记录`);
          return t`你已确认并移除了该成品文件记录。`;
        }
        case 'delete_media_asset': {
          if (confirmation.assetId === undefined || confirmation.assetId === '') {
            throw new Error(t`缺少要移除的素材标识。`);
          }
          await deleteMediaAsset.mutateAsync(confirmation.assetId);
          toast.success(t`已移除媒体素材`);
          return t`你已确认并移除了该媒体素材。`;
        }
        case 'launch_cs2_playback': {
          if (confirmation.demoId === undefined || confirmation.demoId === '') {
            throw new Error(t`缺少要回放的 Demo 标识。`);
          }
          await launchPlayback.mutateAsync({
            demoId: confirmation.demoId,
            options: {
              ...(confirmation.startTick === undefined ? {} : { start_tick: confirmation.startTick }),
              ...(confirmation.playerId === undefined ? {} : { player: confirmation.playerId }),
            },
          });
          toast.success(t`正在启动隔离 CS2 回放`);
          return t`你已允许启动隔离 CS2 回放。`;
        }
        case 'stop_cs2_playback': {
          await stopPlayback.mutateAsync();
          toast.success(t`已停止 CS2 回放`);
          return t`你已确认停止 CS2 回放。`;
        }
        case 'rewrite_demo_cosmetics': {
          if (confirmation.demoId === undefined || confirmation.demoId === '') {
            throw new Error(t`缺少目标 Demo 标识。`);
          }
          await rewriteCosmetics.mutateAsync({
            demoId: confirmation.demoId,
            ...(confirmation.cosmeticPlanId === undefined ? {} : { planId: confirmation.cosmeticPlanId }),
          });
          toast.success(t`已按皮肤计划生成新 Demo`);
          return t`你已确认并生成了覆写皮肤后的新 Demo。`;
        }
      }
    },
    [
      deleteDemos,
      deleteMediaAsset,
      deleteOutput,
      deleteProject,
      launchPlayback,
      options,
      rewriteCosmetics,
      stopPlayback,
    ],
  );

  return { execute, pending };
}
