import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { dataErrorMessage } from '../../../data/errors';
import { Alert, Dialog } from '../../../design/feedback';

export type RecoveryPending = 'config' | 'staged' | 'missing';

export interface RecoveryDialogsProps {
  readonly confirming: RecoveryPending | null;
  readonly onClose: (kind: RecoveryPending) => void;
  readonly configPending: boolean;
  readonly configError: unknown;
  readonly onConfirmConfig: () => void;
  readonly onResetConfig: () => void;
  readonly stagedPending: boolean;
  readonly stagedError: unknown;
  readonly onConfirmStaged: () => void;
  readonly onResetStaged: () => void;
  readonly missingPending: boolean;
  readonly missingError: unknown;
  readonly onConfirmMissing: () => void;
  readonly onResetMissing: () => void;
}

export function RecoveryDialogs({
  confirming,
  onClose,
  configPending,
  configError,
  onConfirmConfig,
  onResetConfig,
  stagedPending,
  stagedError,
  onConfirmStaged,
  onResetStaged,
  missingPending,
  missingError,
  onConfirmMissing,
  onResetMissing,
}: RecoveryDialogsProps) {
  return (
    <>
      <Dialog
        open={confirming === 'config'}
        tone="destructive"
        title={<Trans>用备份覆盖当前配置？</Trans>}
        confirmLabel={<Trans>覆盖并恢复</Trans>}
        busy={configPending}
        onConfirm={onConfirmConfig}
        onClose={() => onClose('config')}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              将用上一次自动备份覆盖当前配置。备份之后的设置改动会丢失，无法撤销。
            </Trans>
          </p>
          {configError !== null && configError !== undefined ? (
            <Alert variant="danger" onDismiss={onResetConfig}>
              {dataErrorMessage(configError) ?? t`恢复配置失败，请重试。`}
            </Alert>
          ) : null}
        </div>
      </Dialog>

      <Dialog
        open={confirming === 'staged'}
        tone="destructive"
        title={<Trans>清理未完成的暂存成品文件？</Trans>}
        confirmLabel={<Trans>清理</Trans>}
        busy={stagedPending}
        onConfirm={onConfirmStaged}
        onClose={() => onClose('staged')}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              将删除暂存目录中的未完成文件。如需保留用于恢复，请先将文件复制到其他目录。
            </Trans>
          </p>
          {stagedError !== null && stagedError !== undefined ? (
            <Alert variant="danger" onDismiss={onResetStaged}>
              {dataErrorMessage(stagedError) ?? t`清理暂存文件失败，请重试。`}
            </Alert>
          ) : null}
        </div>
      </Dialog>

      <Dialog
        open={confirming === 'missing'}
        tone="destructive"
        title={<Trans>清理失效记录？</Trans>}
        confirmLabel={<Trans>清理</Trans>}
        busy={missingPending}
        onConfirm={onConfirmMissing}
        onClose={() => onClose('missing')}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              将移除找不到文件的记录。如果文件只是被移动，请先放回原位，以免对应记录被移除。
            </Trans>
          </p>
          {missingError !== null && missingError !== undefined ? (
            <Alert variant="danger" onDismiss={onResetMissing}>
              {dataErrorMessage(missingError) ?? t`清理失效记录失败，请重试。`}
            </Alert>
          ) : null}
        </div>
      </Dialog>
    </>
  );
}
