/*
 * pages/ — 恢复中心 (spec §7 `/recovery`).
 */

import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useState, type ReactNode } from 'react';

import { Skeleton } from '../../../design/data';
import { Alert, Dialog, StatusDot } from '../../../design/feedback';
import { Page, Toolbar } from '../../../design/layout';
import { Badge, Button, Surface, cn } from '../../../design/primitives';
import { dataErrorMessage } from '../../../data/errors';
import { useCleanupMissingOutputs, useCleanupStagedOutputs, useRecoveryScan } from '../../../data/outputs';
import { formatBytes } from '../../../domain/media/outputModel';

type RecoveryPending = 'staged' | 'missing';

export function RecoveryPage() {
  const scan = useRecoveryScan();
  const cleanupStaged = useCleanupStagedOutputs();
  const cleanupMissing = useCleanupMissingOutputs();
  const [confirming, setConfirming] = useState<RecoveryPending | null>(null);

  const busy = cleanupStaged.isPending || cleanupMissing.isPending;
  const blockedReason = t`正在处理`;
  const stagedFiles = scan.data?.staged.files;
  const stagedBytes = scan.data === undefined ? null : formatBytes(scan.data.staged.bytes);
  const missingRecords = scan.data?.missing.records;
  const scanUnavailable = scan.isPending || scan.isError;
  const scanUnavailableReason = scan.isPending ? t`正在扫描清理范围` : t`请先重试扫描，确认需要清理的内容`;
  const actionError =
    dataErrorMessage(cleanupStaged.error)
    ?? dataErrorMessage(cleanupMissing.error);
  const openConfirm = (kind: RecoveryPending) => {
    cleanupStaged.reset();
    cleanupMissing.reset();
    setConfirming(kind);
  };

  const activeError =
    confirming === 'staged'
      ? (cleanupStaged.isError ? cleanupStaged.error : null)
      : confirming === 'missing'
        ? (cleanupMissing.isError ? cleanupMissing.error : null)
        : null;

  return (
    <Page
      toolbar={
        <Toolbar
          title={<Trans>恢复中心</Trans>}
          meta={<Trans>先检查范围，再按需恢复或清理</Trans>}
          inlineActionsWhenCollapsed={1}
          actions={[{
            id: 'rescan',
            label: <Trans>重新检查</Trans>,
            disabled: busy || scan.isFetching,
            onSelect: () => { void scan.refetch(); },
            control: <Button disabled={busy || scan.isFetching}
              onClick={() => { void scan.refetch(); }}><Trans>重新检查</Trans></Button>,
          }]}
        />
      }
    >
      <div className="flex flex-none flex-col gap-5 p-6">
        {scan.isError ? (
          <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: () => void scan.refetch() }}>
            <Trans>无法扫描清理范围，请重试。</Trans>
          </Alert>
        ) : null}
        {confirming === null && actionError !== null ? (
          <Alert
            variant="danger"
            detail={actionError}
            action={{
              label: <Trans>知道了</Trans>,
              onAction: () => {
                cleanupStaged.reset();
                cleanupMissing.reset();
              },
            }}
          >
            <Trans>操作未完成，请重新检查后重试。</Trans>
          </Alert>
        ) : null}

        <div data-recovery-list className="flex max-w-[56rem] flex-col gap-4">
          <RecoveryCard
            title={<Trans>未完成的暂存成品文件</Trans>}
            state={
              scan.isPending ? (
                <Skeleton className="h-6 w-32 rounded-sm" />
              ) : scan.data === undefined ? (
                <Badge variant="neutral" size="sm" className="rounded-sm border-divider bg-neutral-100 py-0.5 text-neutral-600">
                  <Trans>读不到状态</Trans>
                </Badge>
              ) : stagedFiles === 0 ? (
                <Badge
                  variant="neutral"
                  size="sm"
                  className={
                    scan.data.staged.scan_limited
                      ? 'gap-1.5 rounded-sm border-warn-border bg-warn-surface py-0.5 font-medium text-warn-text'
                      : 'gap-1.5 rounded-sm border-ok-border bg-ok-surface py-0.5 font-medium text-ok-text'
                  }
                  data-recovery-staged="0"
                >
                  <StatusDot status={scan.data.staged.scan_limited ? 'warn' : 'ok'} size="sm" />
                  {scan.data.staged.scan_limited
                    ? <Trans>本次扫描未发现暂存文件，仅检查了部分内容</Trans>
                    : <Trans>暂存目录里没有未完成的文件</Trans>}
                </Badge>
              ) : (
                <Badge
                  variant="neutral"
                  size="sm"
                  className="flex-wrap gap-1.5 rounded-sm border-warn-border bg-warn-surface py-0.5 font-medium tabular-nums text-warn-text"
                  data-recovery-staged={String(scan.data.staged.files)}
                >
                  <StatusDot status="warn" size="sm" />
                  <Plural value={scan.data.staged.files} other="# 个未完成的文件" />
                  {stagedBytes === null ? null : <span>· {stagedBytes}</span>}
                  {scan.data.staged.scan_limited ? (
                    <span>
                      <Trans>· 只扫描了一部分</Trans>
                    </span>
                  ) : null}
                </Badge>
              )
            }
            effect={<Trans>删除录制或导出中断后留在暂存目录中的未完成文件。</Trans>}
            action={
              <Button
                variant="secondary"
                size="sm"
                data-recovery-action="staged"
                disabled={busy || scanUnavailable || stagedFiles === 0}
                disabledReason={scanUnavailable ? scanUnavailableReason : stagedFiles === 0
                  ? scan.data?.staged.scan_limited ? t`请重新检查，确认清理范围` : t`没有需要清理的暂存文件`
                  : blockedReason}
                onClick={() => openConfirm('staged')}
              >
                <Trans>清理暂存成片</Trans>
              </Button>
            }
            resultTone={cleanupStaged.data !== undefined && cleanupStaged.data.failed > 0 ? 'warn' : 'ok'}
            result={
              cleanupStaged.data === undefined ? null : (
                <>
                  <Plural
                    value={cleanupStaged.data.deleted}
                    _0="没有需要清理的暂存文件。"
                    other="已清理 # 个暂存文件。"
                  />
                  {cleanupStaged.data.failed > 0 ? (
                    <Trans> 另有 {cleanupStaged.data.failed} 个文件未能删除，可能正被占用。</Trans>
                  ) : null}
                  {cleanupStaged.data.scan_limited ? (
                    <Trans> 这次只扫描了一部分，可能还有剩余。</Trans>
                  ) : null}
                </>
              )
            }
          />

          <RecoveryCard
            title={<Trans>指向不存在文件的记录</Trans>}
            state={
              scan.isPending ? (
                <Skeleton className="h-6 w-32 rounded-sm" />
              ) : scan.data === undefined ? (
                <Badge variant="neutral" size="sm" className="rounded-sm border-divider bg-neutral-100 py-0.5 text-neutral-600">
                  <Trans>读不到状态</Trans>
                </Badge>
              ) : missingRecords === 0 ? (
                <Badge
                  variant="neutral"
                  size="sm"
                  className={
                    scan.data.missing.scan_limited
                      ? 'gap-1.5 rounded-sm border-warn-border bg-warn-surface py-0.5 font-medium text-warn-text'
                      : 'gap-1.5 rounded-sm border-ok-border bg-ok-surface py-0.5 font-medium text-ok-text'
                  }
                  data-recovery-missing="0"
                >
                  <StatusDot status={scan.data.missing.scan_limited ? 'warn' : 'ok'} size="sm" />
                  {scan.data.missing.scan_limited
                    ? <Trans>本次扫描未发现失效记录，仅检查了部分内容</Trans>
                    : <Trans>所有记录都能找到文件</Trans>}
                </Badge>
              ) : (
                <Badge
                  variant="neutral"
                  size="sm"
                  className="flex-wrap gap-1.5 rounded-sm border-warn-border bg-warn-surface py-0.5 font-medium tabular-nums text-warn-text"
                  data-recovery-missing={String(scan.data.missing.records)}
                >
                  <StatusDot status="warn" size="sm" />
                  <Plural value={scan.data.missing.records} other="# 条记录找不到文件" />
                  {scan.data.missing.scan_limited ? (
                    <span>
                      <Trans>· 只扫描了一部分</Trans>
                    </span>
                  ) : null}
                </Badge>
              )
            }
            effect={<Trans>文件移动或删除后，资料库中的对应记录会失效。此操作仅移除失效记录。</Trans>}
            action={
              <Button
                variant="secondary"
                size="sm"
                data-recovery-action="missing"
                disabled={busy || scanUnavailable || missingRecords === 0}
                disabledReason={scanUnavailable ? scanUnavailableReason : missingRecords === 0
                  ? scan.data?.missing.scan_limited ? t`请重新检查，确认清理范围` : t`没有失效记录`
                  : blockedReason}
                onClick={() => openConfirm('missing')}
              >
                <Trans>清理失效记录</Trans>
              </Button>
            }
            result={
              cleanupMissing.data === undefined ? null : (
                <>
                  <Plural
                    value={cleanupMissing.data.deleted}
                    _0="没有失效记录。"
                    other="已移除 # 条失效记录。"
                  />
                  {cleanupMissing.data.scan_limited ? (
                    <Trans> 这次只扫描了一部分，可能还有剩余。</Trans>
                  ) : null}
                </>
              )
            }
          />
        </div>
      </div>

      <Dialog
        open={confirming !== null}
        tone="destructive"
        title={
          confirming === 'staged'
            ? <Trans>清理未完成的暂存成品文件？</Trans>
            : <Trans>清理失效记录？</Trans>
        }
        confirmLabel={<Trans>清理</Trans>}
        busy={confirming === 'staged' ? cleanupStaged.isPending : cleanupMissing.isPending}
        onConfirm={() => {
          if (confirming === 'staged') {
            void cleanupStaged.mutateAsync().then(() => setConfirming(null)).catch(() => undefined);
          } else if (confirming === 'missing') {
            void cleanupMissing.mutateAsync(undefined).then(() => setConfirming(null)).catch(() => undefined);
          }
        }}
        onClose={() => {
          const kind = confirming;
          setConfirming(null);
          if (kind === 'staged') cleanupStaged.reset();
          else if (kind === 'missing') cleanupMissing.reset();
        }}
      >
        <div className="flex flex-col gap-3">
          <p>
            {confirming === 'staged' ? (
              <Trans>
                将删除暂存目录中的未完成文件。如需保留用于恢复，请先将文件复制到其他目录。
              </Trans>
            ) : (
              <Trans>
                将移除找不到文件的记录。如果文件只是被移动，请先放回原位，以免对应记录被移除。
              </Trans>
            )}
          </p>
          {activeError !== null && activeError !== undefined ? (
            <Alert
              variant="danger"
              onDismiss={() => {
                if (confirming === 'staged') cleanupStaged.reset();
                else cleanupMissing.reset();
              }}
            >
              {dataErrorMessage(activeError)
                ?? (confirming === 'staged' ? t`清理暂存文件失败，请重试。` : t`清理失效记录失败，请重试。`)}
            </Alert>
          ) : null}
        </div>
      </Dialog>
    </Page>
  );
}

interface RecoveryCardProps {
  readonly title: ReactNode;
  readonly state: ReactNode;
  readonly effect: ReactNode;
  readonly action: ReactNode;
  readonly result?: ReactNode;
  readonly resultTone?: 'ok' | 'warn' | undefined;
}

function RecoveryCard({ title, state, effect, action, result, resultTone = 'ok' }: RecoveryCardProps) {
  return (
    <Surface asChild className="flex flex-none flex-col overflow-hidden transition-colors hover:border-neutral-500">
      <section>
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-divider bg-surface-chrome px-5 py-3.5">
          <h2 className="text-md font-medium text-text">{title}</h2>
          <div className="flex flex-wrap items-center gap-2">{state}</div>
        </div>
        <div className="flex flex-col gap-4 p-5 sm:flex-row sm:items-start sm:justify-between sm:gap-6">
          <div className="flex min-w-0 flex-1 flex-col gap-2">
            <p className="max-w-prose text-sm leading-relaxed text-text">{effect}</p>
            {result === null || result === undefined ? null : (
              <p
                role="status"
                className={cn(
                  'mt-1 text-sm font-medium leading-relaxed',
                  resultTone === 'warn' ? 'text-warn-text' : 'text-ok-text',
                )}
                data-recovery-result=""
              >
                {result}
              </p>
            )}
          </div>
          <div className="flex flex-none flex-col items-stretch sm:items-end">
            {action}
          </div>
        </div>
      </section>
    </Surface>
  );
}
