import { Trans } from '@lingui/react/macro';

import { dataErrorMessage } from '../../../data/errors';
import { Alert } from '../../../design/feedback';
import type { LibraryActions } from './useLibraryActions';

export interface LibraryErrorAlertsProps {
  readonly actions: LibraryActions;
}

export function LibraryErrorAlerts({ actions }: LibraryErrorAlertsProps) {
  const { updateDemo, tagBatch, createTag, startAnalysis, launchPlayback, navigate } = actions;
  const remarkError = dataErrorMessage(updateDemo.error);
  const tagError = dataErrorMessage(tagBatch.error) ?? dataErrorMessage(createTag.error);
  const tagBusy = tagBatch.isPending || createTag.isPending;
  const analysisError = dataErrorMessage(startAnalysis.error);
  const playbackError = dataErrorMessage(launchPlayback.error);
  const createProjectError = actions.createProjectError;

  return (
    <>
      {remarkError === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          detail={remarkError}
          onDismiss={() => updateDemo.reset()}
          action={{
            label: <Trans>重试保存备注</Trans>,
            disabled: updateDemo.isPending,
            onAction: () => {
              if (updateDemo.variables !== undefined) updateDemo.mutate(updateDemo.variables);
            },
          }}
        >
          <Trans>备注没有保存。重试会保存到原来的比赛。</Trans>
        </Alert>
      )}
      {tagError === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          detail={tagError}
          onDismiss={() => {
            tagBatch.reset();
            createTag.reset();
          }}
          action={{
            label: <Trans>重试标签操作</Trans>,
            disabled: tagBusy,
            onAction: () => {
              if (tagBatch.isError && tagBatch.variables !== undefined) tagBatch.mutate(tagBatch.variables);
              else if (createTag.isError && createTag.variables !== undefined) createTag.mutate(createTag.variables);
            },
          }}
        >
          <Trans>标签没有更新。重试会使用原来选择的比赛和标签。</Trans>
        </Alert>
      )}
      {analysisError === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          onDismiss={() => startAnalysis.reset()}
          action={{
            label: <Trans>重试</Trans>,
            disabled: startAnalysis.isPending,
            onAction: () => {
              const ids = startAnalysis.variables;
              if (ids !== undefined) startAnalysis.mutate(ids);
            },
          }}
        >
          {analysisError}
        </Alert>
      )}
      {playbackError === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          onDismiss={() => launchPlayback.reset()}
          action={{
            label: <Trans>重试回放</Trans>,
            disabled: launchPlayback.isPending,
            onAction: () => {
              const demoId = launchPlayback.variables;
              if (demoId !== undefined) launchPlayback.mutate(demoId);
            },
          }}
        >
          {playbackError}
        </Alert>
      )}
      {createProjectError === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          onDismiss={actions.dismissCreateProjectError}
          action={{ label: <Trans>查看作品</Trans>, onAction: () => void navigate('/projects') }}
          detail={<Trans>若作品已创建，可从作品列表打开并继续添加素材。</Trans>}
        >
          {createProjectError}
        </Alert>
      )}
    </>
  );
}
