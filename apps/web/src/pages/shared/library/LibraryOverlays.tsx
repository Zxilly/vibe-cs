import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import type { Dispatch, SetStateAction } from 'react';

import { dataErrorMessage } from '../../../data/errors';
import { Alert, Dialog } from '../../../design/feedback';
import { Field, Input } from '../../../design/primitives';
import type { AppConfig, DemoWatchStatus, ReviewTag } from '../../../shared/desktop/dto';
import { AddWatchDirectoryDialog } from './AddWatchDirectoryDialog';
import { ColumnConfigDialog } from './ColumnConfigDialog';
import { DeleteDemosDialog } from './DeleteDemosDialog';
import { ImportDemoDialog } from './ImportDemoDialog';
import { SaveViewDialog } from './SaveViewDialog';
import { WatchDirectoriesDrawer } from './WatchDirectoriesDrawer';
import type { LibraryAddress } from './libraryQuery';
import type { SavedLibraryView } from './librarySession';
import type { LibraryActions } from './useLibraryActions';

/** One overlay at a time — dialogs and one drawer. */
export type LibraryOverlay = 'import' | 'watch' | 'watch-add' | 'columns' | 'save-view' | 'create-tag' | null;

export interface LibraryOverlaysProps {
  readonly overlay: LibraryOverlay;
  readonly setOverlay: (next: LibraryOverlay) => void;
  readonly address: LibraryAddress;
  readonly hiddenColumns: ReadonlySet<string>;
  readonly setHiddenColumns: (next: ReadonlySet<string>) => void;
  readonly savedViews: readonly SavedLibraryView[];
  readonly saveView: (name: string, address: LibraryAddress) => void;
  readonly reviewTagList: readonly ReviewTag[];
  readonly selected: ReadonlySet<string>;
  readonly setSelected: Dispatch<SetStateAction<ReadonlySet<string>>>;
  readonly activeDemoId: string | null;
  readonly setActiveDemoId: (id: string | null) => void;
  readonly newTagDraft: string;
  readonly setNewTagDraft: (draft: string) => void;
  readonly configData: AppConfig | undefined;
  readonly configError: unknown;
  readonly onRetryConfig: () => void;
  readonly watchStatus: DemoWatchStatus | undefined;
  readonly watchLoading: boolean;
  readonly watchError: unknown;
  readonly onRetryWatch: () => void;
  readonly actions: LibraryActions;
}

export function LibraryOverlays({
  overlay,
  setOverlay,
  address,
  hiddenColumns,
  setHiddenColumns,
  savedViews,
  saveView,
  reviewTagList,
  selected,
  setSelected,
  activeDemoId,
  setActiveDemoId,
  newTagDraft,
  setNewTagDraft,
  configData,
  configError,
  onRetryConfig,
  watchStatus,
  watchLoading,
  watchError,
  onRetryWatch,
  actions,
}: LibraryOverlaysProps) {
  const {
    columns,
    importDemos,
    deleteDemos,
    deleteTargets,
    setDeleteTargets,
    tagBatch,
    createTag,
    setWatchPaths,
    rescan,
    createAndApplyTag,
    setWatchDirectories,
  } = actions;

  const watchPaths = configData?.demo_watch_paths ?? [];
  const watchBusy = setWatchPaths.isPending || rescan.isPending;
  const tagBusy = tagBatch.isPending || createTag.isPending;

  const trimmedTag = newTagDraft.trim();
  const duplicateTag = trimmedTag !== '' && reviewTagList.some(
    (tag) => tag.name.trim().toLowerCase() === trimmedTag.toLowerCase(),
  );
  const submitTag = () => {
    if (trimmedTag === '' || duplicateTag || tagBusy) return;
    void createAndApplyTag(trimmedTag, [...selected]).then(() => {
      setNewTagDraft('');
      setOverlay(null);
    }).catch(() => undefined);
  };

  return (
    <>
      <ImportDemoDialog
        open={overlay === 'import'}
        onClose={() => {
          setOverlay(null);
          importDemos.reset();
        }}
        onImport={(files) => importDemos.mutateAsync(files)}
        importing={importDemos.isPending}
        error={dataErrorMessage(importDemos.error)}
      />

      <WatchDirectoriesDrawer
        open={overlay === 'watch' || overlay === 'watch-add'}
        onClose={() => {
          setOverlay(null);
          setWatchPaths.reset();
          rescan.reset();
        }}
        status={watchStatus}
        loading={watchLoading}
        error={dataErrorMessage(watchError) ?? dataErrorMessage(configError)}
        onRetry={() => {
          onRetryWatch();
          onRetryConfig();
        }}
        actionError={dataErrorMessage(setWatchPaths.error) ?? dataErrorMessage(rescan.error)}
        onRetryAction={() => {
          if (setWatchPaths.isError && setWatchPaths.variables !== undefined) setWatchPaths.mutate(setWatchPaths.variables);
          else rescan.mutate();
        }}
        writeDisabledReason={configData === undefined ? t`请先读取应用配置` : undefined}
        onAdd={() => {
          setWatchPaths.reset();
          setOverlay('watch-add');
        }}
        onRemove={(path) => {
          rescan.reset();
          if (configData !== undefined) {
            setWatchPaths.mutate({
              config: configData,
              paths: watchPaths.filter((entry) => entry !== path),
            });
          }
        }}
        onRescan={() => {
          setWatchPaths.reset();
          rescan.mutate();
        }}
        busy={watchBusy}
      />

      <AddWatchDirectoryDialog
        open={overlay === 'watch-add'}
        onClose={() => {
          setWatchPaths.reset();
          setOverlay('watch');
        }}
        existingPaths={watchPaths}
        onAdd={(path) => setWatchDirectories([...watchPaths, path])}
        saving={setWatchPaths.isPending}
        error={dataErrorMessage(setWatchPaths.error)}
      />

      <ColumnConfigDialog
        open={overlay === 'columns'}
        onClose={() => {
          setOverlay(null);
        }}
        columns={columns}
        hidden={hiddenColumns}
        onApply={setHiddenColumns}
      />

      <SaveViewDialog
        open={overlay === 'save-view'}
        onClose={() => {
          setOverlay(null);
        }}
        existingNames={savedViews.map((view) => view.name)}
        onSave={(name) => {
          saveView(name, address);
        }}
      />

      <Dialog
        open={overlay === 'create-tag'}
        title={<Trans>新建标签</Trans>}
        confirmLabel={<Trans>创建并应用</Trans>}
        busy={tagBusy}
        confirmDisabled={trimmedTag === '' || duplicateTag}
        confirmDisabledReason={duplicateTag ? t`已经有一个同名的标签` : trimmedTag === '' ? t`请先输入标签名称` : undefined}
        onClose={() => {
          setOverlay(null);
          setNewTagDraft('');
          createTag.reset();
        }}
        onConfirm={submitTag}
      >
        <div className="flex flex-col gap-3">
          <Field
            label={<Trans>标签名称</Trans>}
            {...(duplicateTag ? { error: <Trans>已经有一个同名的标签</Trans> } : {})}
          >
            {(control) => (
              <Input
                {...control}
                value={newTagDraft}
                disabled={tagBusy}
                placeholder={t`例如：残局、待剪素材`}
                invalid={duplicateTag}
                onChange={(event) => setNewTagDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    submitTag();
                  }
                }}
              />
            )}
          </Field>
          {createTag.isError ? (
            <Alert variant="danger" onDismiss={() => createTag.reset()}>
              {dataErrorMessage(createTag.error) ?? t`标签创建失败，请重试`}
            </Alert>
          ) : null}
        </div>
      </Dialog>

      <DeleteDemosDialog
        open={deleteTargets !== null}
        onClose={() => {
          setDeleteTargets(null);
          deleteDemos.reset();
        }}
        demos={deleteTargets ?? []}
        onDelete={async () => {
          const targetIds = (deleteTargets ?? []).map((demo) => demo.id);
          if (targetIds.length === 0) return;
          await deleteDemos.mutateAsync(targetIds);
          const deletedSet = new Set(targetIds);
          setSelected((current) => {
            const next = new Set([...current].filter((id) => !deletedSet.has(id)));
            return next.size === current.size ? current : next;
          });
          if (activeDemoId !== null && deletedSet.has(activeDemoId)) setActiveDemoId(null);
        }}
        deleting={deleteDemos.isPending}
        error={dataErrorMessage(deleteDemos.error)}
      />
    </>
  );
}
