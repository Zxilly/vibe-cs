import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { Skeleton } from '../../../design/data';
import { Toolbar } from '../../../design/layout';
import { Button, Seg } from '../../../design/primitives';
import type { LibraryView } from './libraryQuery';

export interface LibraryToolbarProps {
  readonly loadingMeta: boolean;
  readonly totalDemos: number | undefined;
  readonly watchRootCount: number | undefined;
  readonly view: LibraryView;
  readonly onChangeView: (view: LibraryView) => void;
  readonly onOpenSteam: () => void;
  readonly onOpenWatch: () => void;
  readonly primary: ReactNode;
}

export function LibraryToolbar({
  loadingMeta,
  totalDemos,
  watchRootCount,
  view,
  onChangeView,
  onOpenSteam,
  onOpenWatch,
  primary,
}: LibraryToolbarProps) {
  return (
    <Toolbar
      title={<Trans>Demo 资料库</Trans>}
      meta={
        loadingMeta ? (
          <Skeleton width="7rem" />
        ) : (
          <>
            <Plural value={totalDemos ?? 0} other="# 场" />
            {' · '}
            <Plural value={watchRootCount ?? 0} other="# 个监听目录" />
          </>
        )
      }
      // Keep only the view switch inline when collapsed (<= 1100px) so
      // Steam 下载 and 监听目录 fold cleanly into 更多 ▾ without crushing
      // the page title at 768px; 导入 Demo stays in `primary` (§8).
      inlineActionsWhenCollapsed={1}
      actions={[
        {
          id: 'view',
          label: <Trans>切换视图</Trans>,
          control: (
            <Seg<LibraryView>
              name="library-view"
              aria-label={t`视图`}
              value={view}
              options={[
                { value: 'table', label: t`表格` },
                { value: 'card', label: t`卡片` },
              ]}
              onChange={onChangeView}
            />
          ),
        },
        {
          id: 'steam',
          label: <Trans>Steam 下载</Trans>,
          control: (
            <Button variant="ghost" onClick={onOpenSteam}>
              <Trans>Steam 下载</Trans>
            </Button>
          ),
          onSelect: onOpenSteam,
        },
        {
          id: 'watch',
          label: <Trans>监听目录</Trans>,
          onSelect: onOpenWatch,
          control: (
            <Button variant="ghost" onClick={onOpenWatch}>
              <Trans>监听目录</Trans>
            </Button>
          ),
        },
      ]}
      primary={primary}
    />
  );
}
