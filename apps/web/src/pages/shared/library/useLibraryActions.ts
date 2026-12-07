import { t } from '@lingui/core/macro';
import { useMemo, useState } from 'react';
import { useNavigate } from 'react-router-dom';

import { useSetDemoWatchPaths } from '../../../data/config';
import {
  useCreateReviewTag,
  useDeleteDemos,
  useExportDemoMetadata,
  useImportDemoPaths,
  useLaunchDemoPlayback,
  useRescanDemoWatch,
  useStartDemoAnalysis,
  useUpdateDemo,
  useUpdateDemoMetadataBatch,
} from '../../../data/demos';
import { dataErrorMessage } from '../../../data/errors';
import { useNativeShell, useNativeShellAction, useRevealPath } from '../../../data/nativeShell';
import { toast } from '../../../design/feedback';
import { useCreateDemoProject } from '../../../domain/project/createDemoProject';
import type { AppConfig, DemoQuery } from '../../../shared/desktop/dto';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { libraryColumns, type DemoOverflowHandlers } from './libraryColumns';

const DEFAULT_TAG_COLOR = 'var(--color-accent)';

export interface UseLibraryActionsOptions {
  readonly query: DemoQuery;
  readonly preferredProjectId: string | null;
  readonly configData: AppConfig | undefined;
}

export function useLibraryActions({ query, preferredProjectId, configData }: UseLibraryActionsOptions) {
  const navigate = useNavigate();
  const demoProject = useCreateDemoProject();
  const nativeShell = useNativeShell();
  const shellAction = useNativeShellAction();
  const revealPath = useRevealPath();

  const [deleteTargets, setDeleteTargets] = useState<readonly DemoSummary[] | null>(null);
  const [dismissedCreateError, setDismissedCreateError] = useState<unknown>(null);

  const importDemos = useImportDemoPaths();
  const deleteDemos = useDeleteDemos();
  const startAnalysis = useStartDemoAnalysis();
  const launchPlayback = useLaunchDemoPlayback();
  const updateDemo = useUpdateDemo();
  const tagBatch = useUpdateDemoMetadataBatch();
  const createTag = useCreateReviewTag();
  const setWatchPaths = useSetDemoWatchPaths();
  const rescan = useRescanDemoWatch();
  const exportMetadata = useExportDemoMetadata();

  /*
   * 「导出元数据」: the rows the current filters match, as one JSON file the
   * user places with the shell's save dialog. A toast rather than a Notice for
   * the outcome, as `useRevealPath` does: the retry is the same click, and a
   * box that outlives the question would say nothing more.
   */
  const exportToFile = () => {
    void exportMetadata
      .mutateAsync({ format: 'json', query })
      .then((bytes) =>
        nativeShell.saveBytes({
          title: t`导出资料库元数据`,
          defaultFileName: `demo-library-${new Date().toISOString().slice(0, 10)}.json`,
          filters: [{ name: 'JSON', extensions: ['json'] }],
          bytes: new Uint8Array(bytes),
        }),
      )
      .then((path) => {
        if (path !== null) toast.success(t`元数据已导出`, { description: path });
      })
      .catch((error: unknown) => {
        toast.error(t`元数据没能导出`, { description: dataErrorMessage(error) ?? undefined });
      });
  };

  const analyse = (demoIds: readonly string[]) => {
    if (demoIds.length === 0) return;
    startAnalysis.mutate(demoIds);
  };

  const createProject = (demos: readonly DemoSummary[]) => {
    if (demos.length === 0) return;
    setDismissedCreateError(null);
    void demoProject.create(demos)
      .then((project) => void navigate(`/projects/${encodeURIComponent(project.id)}`))
      .catch(() => undefined);
  };

  const openDelete = (demos: readonly DemoSummary[]) => {
    if (demos.length === 0) return;
    deleteDemos.reset();
    setDeleteTargets(demos);
  };

  const createAndApplyTag = async (name: string, demoIds: readonly string[]) => {
    const tag = await createTag.mutateAsync({ name, color: DEFAULT_TAG_COLOR });
    if (demoIds.length > 0) {
      await tagBatch.mutateAsync({
        demo_ids: [...demoIds],
        set_match_source: false,
        match_source: null,
        add_tag_ids: [tag.id],
        remove_tag_ids: [],
      });
    }
    toast.success(t`已创建并应用标签「${tag.name}」`);
  };

  const setWatchDirectories = async (paths: readonly string[]) => {
    const current = configData;
    if (current === undefined) throw new Error(t`配置还没读出来，稍后再试`);
    await setWatchPaths.mutateAsync({ config: current, paths });
  };

  const overflowHandlers: DemoOverflowHandlers = useMemo(
    () => ({
      onCreateProject: (demo: DemoSummary) => createProject([demo]),
      createButtonProps: {
        disabled: demoProject.pending,
        ...(demoProject.pending ? { disabledReason: t`正在创建作品` } : {}),
      },
      onPlay: (demo: DemoSummary) => launchPlayback.mutate(demo.id),
      playButtonProps: {
        disabled: launchPlayback.isPending,
        ...(launchPlayback.isPending ? { disabledReason: t`正在启动回放` } : {}),
      },
      onReveal: (demo: DemoSummary) => revealPath(demo.path),
      revealButtonProps: shellAction.buttonProps,
      onDelete: (demo: DemoSummary) => openDelete([demo]),
      deleteButtonProps: {
        disabled: deleteDemos.isPending,
        ...(deleteDemos.isPending ? { disabledReason: t`正在删除` } : {}),
      },
    }),
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- mutation methods are stable; pending flags and shell availability drive menu props
    [deleteDemos.isPending, demoProject.pending, launchPlayback.isPending, shellAction.buttonProps],
  );

  const columns = useMemo(
    () =>
      libraryColumns({
        ...overflowHandlers,
        onAnalyse: (demo: DemoSummary) => {
          analyse([demo.id]);
        },
        analyseButtonProps: { disabled: startAnalysis.isPending },
        workspaceHref: (demo: DemoSummary) => {
          const target = `/match/${encodeURIComponent(demo.id)}`;
          return preferredProjectId === null
            ? target
            : `${target}?${new URLSearchParams({ view: 'replay', project: preferredProjectId }).toString()}`;
        },
      }),
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- the callbacks reach stable `mutate` functions; the pending flags are what the columns draw
    [overflowHandlers, preferredProjectId, startAnalysis.isPending],
  );

  const createProjectError =
    demoProject.error === dismissedCreateError ? null : dataErrorMessage(demoProject.error);

  return {
    navigate,
    demoProject,
    shellAction,
    revealPath,
    deleteTargets,
    setDeleteTargets,
    dismissCreateProjectError: () => setDismissedCreateError(demoProject.error),
    createProjectError,
    importDemos,
    deleteDemos,
    startAnalysis,
    launchPlayback,
    updateDemo,
    tagBatch,
    createTag,
    setWatchPaths,
    rescan,
    exportMetadata,
    exportToFile,
    analyse,
    createProject,
    openDelete,
    createAndApplyTag,
    setWatchDirectories,
    overflowHandlers,
    columns,
  };
}

export type LibraryActions = ReturnType<typeof useLibraryActions>;
