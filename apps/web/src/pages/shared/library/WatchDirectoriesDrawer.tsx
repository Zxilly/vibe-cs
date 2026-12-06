/*
 * pages/library — 「监听目录」, behind the toolbar's secondary button.
 *
 * The artboard draws only the *adding* half as a dialog (「添加监听目录」). The
 * other half — which folders are being watched, whether each one is still
 * there, and 「停止监听」 — has to live somewhere, and it is not a confirmation:
 * it is a list you read and edit while the table behind it stays useful. That
 * is the artboard's own definition of a Drawer (「Drawer 承载详情与非阻断编辑」),
 * so this is a Drawer, and the add step it launches stays the drawn Dialog.
 *
 * What each row shows is `DemoWatchStatus.roots[]` verbatim — `state` is the
 * service's own word (`watching | missing | rejected | duplicate | error |
 * disabled`) and `message` its own explanation. A rejected root is exactly the
 * artboard's 「不接受符号链接根目录」 arriving as an answer instead of a guess.
 */

import type { MessageDescriptor } from '@lingui/core';
import { msg, t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Plural, Trans } from '@lingui/react/macro';
import { Skeleton } from '../../../design/data';
import { Drawer, Alert, StatusDot, type StatusDotStatus } from '../../../design/feedback';
import { Button } from '../../../design/primitives';
import type { DemoWatchStatus } from '../../../shared/desktop/dto';

/**
 * `DemoWatchRootStatus.state` is a plain `string` on the wire — Rust writes it
 * as a `&'static str` from a `match` arm — so this table is a lookup with a
 * fallback, not a total mapping.
 */
const ROOT_DOT: Readonly<Record<string, StatusDotStatus>> = {
  watching: 'ok',
  missing: 'fail',
  rejected: 'fail',
  duplicate: 'warn',
  error: 'fail',
  disabled: 'idle',
};

const ROOT_STATE_LABEL: Readonly<Record<string, MessageDescriptor>> = {
  watching: msg`监听中`,
  missing: msg`目录缺失`,
  rejected: msg`已拒绝`,
  duplicate: msg`重复目录`,
  error: msg`监听异常`,
  disabled: msg`已停用`,
};

const WATCH_SKELETON_WIDTHS = ['78%', '64%', '86%'] as const;

export interface WatchDirectoriesDrawerProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly status: DemoWatchStatus | undefined;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRetry: () => void;
  readonly actionError: string | null;
  readonly onRetryAction: () => void;
  readonly writeDisabledReason?: string | undefined;
  readonly onAdd: () => void;
  readonly onRemove: (path: string) => void;
  readonly onRescan: () => void;
  readonly busy: boolean;
}

export function WatchDirectoriesDrawer({
  open,
  onClose,
  status,
  loading,
  error,
  onRetry,
  actionError,
  onRetryAction,
  writeDisabledReason,
  onAdd,
  onRemove,
  onRescan,
  busy,
}: WatchDirectoriesDrawerProps) {
  const { i18n } = useLingui();
  const roots = status?.roots ?? [];

  return (
    <Drawer
      open={open}
      onClose={onClose}
      title={<Trans>监听目录</Trans>}
      description={loading ? undefined : <Plural value={roots.length} other="# 个目录" />}
      footer={
        <>
          <Button size="sm" onClick={onRescan} disabled={busy}>
            <Trans>重新扫描</Trans>
          </Button>
          <Button size="sm" variant="primary" onClick={onAdd} disabled={busy || writeDisabledReason !== undefined} disabledReason={writeDisabledReason}>
            <Trans>添加目录</Trans>
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {error === null ? null : (
          <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onRetry }}>
            {error}
          </Alert>
        )}
        {actionError === null ? null : (
          <Alert variant="danger" action={{ label: <Trans>重试操作</Trans>, onAction: onRetryAction, disabled: busy }}>
            {actionError}
          </Alert>
        )}

        {loading ? (
          <div role="status" aria-busy="true" className="flex flex-col gap-2">
            <p className="text-xs text-neutral-600">
              <Trans>正在读取监听状态</Trans>
            </p>
            <div aria-hidden="true" className="flex flex-col">
              {WATCH_SKELETON_WIDTHS.map((pathWidth, index) => (
                <div
                  // oxlint-disable-next-line react/no-array-index-key -- a static, never-reordered list; the position is the identity
                  key={index}
                  className="flex min-h-[var(--h-row)] items-center gap-3 border-b border-divider py-2"
                >
                  <Skeleton className="size-2.5 flex-none rounded-full" />
                  <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                    <Skeleton width={pathWidth} />
                    <Skeleton width="44%" className="h-2.5" />
                  </div>
                  <Skeleton width="4rem" className="h-6 flex-none rounded-md" />
                </div>
              ))}
            </div>
          </div>
        ) : null}

        {!loading && error === null && roots.length === 0 ? (
          <p className="text-sm leading-normal text-neutral-700">
            <Trans>还没有监听目录。添加一个之后，新的 .dem 会自动入库。</Trans>
          </p>
        ) : null}

        <ul className="flex flex-col">
          {roots.map((root) => {
            const stateDescriptor = ROOT_STATE_LABEL[root.state];
            const stateLabel = stateDescriptor === undefined ? root.state : i18n._(stateDescriptor);
            return (
              <li
                key={root.path}
                className="flex min-h-[var(--h-row)] items-center gap-3 border-b border-divider py-2"
              >
                <StatusDot status={ROOT_DOT[root.state] ?? 'idle'} size="sm" />
                <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="min-w-0 flex-1 truncate font-mono text-xs" title={root.path}>
                      {root.path}
                    </span>
                    <span className="flex-none text-xs text-neutral-600">{stateLabel}</span>
                  </div>
                  {root.message === null ? null : (
                    <span className="truncate text-xs text-neutral-600" title={root.message}>
                      {root.message}
                    </span>
                  )}
                </div>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={t`停止监听 ${root.path}`}
                  onClick={() => {
                    onRemove(root.path);
                  }}
                  disabled={busy || writeDisabledReason !== undefined}
                  disabledReason={writeDisabledReason}
                >
                  <Trans>停止监听</Trans>
                </Button>
              </li>
            );
          })}
        </ul>

        {status === undefined ? null : (
          <p className="text-xs leading-normal text-neutral-600">
            <Trans>
              上次扫描导入 {status.imported} 个 · 更新 {status.updated} 个 · 缺失 {status.missing} 个
            </Trans>
          </p>
        )}
      </div>
    </Drawer>
  );
}
