import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';

import { OverflowMenu, SelectionBar } from '../../../design/layout';
import { Button } from '../../../design/primitives';
import type { ReviewTag } from '../../../shared/desktop/dto';
import { DEMO_SELECTION_LIMIT } from './libraryQuery';

export interface LibrarySelectionBarProps {
  readonly selected: ReadonlySet<string>;
  readonly startingAnalysis: boolean;
  readonly creatingProject: boolean;
  readonly tagBusy: boolean;
  readonly reviewTagList: readonly ReviewTag[];
  readonly onAnalyseSelected: () => void;
  readonly onClearSelection: () => void;
  readonly onCreateProject: () => void;
  readonly onAddTagToSelected: (tagId: string) => void;
  readonly onRemoveTagFromSelected: (tagId: string) => void;
  readonly onOpenCreateTag: () => void;
  readonly onDeleteSelected: () => void;
}

export function LibrarySelectionBar({
  selected,
  startingAnalysis,
  creatingProject,
  tagBusy,
  reviewTagList,
  onAnalyseSelected,
  onClearSelection,
  onCreateProject,
  onAddTagToSelected,
  onRemoveTagFromSelected,
  onOpenCreateTag,
  onDeleteSelected,
}: LibrarySelectionBarProps) {
  return (
    <SelectionBar
      summary={
        <Trans>
          已选 {selected.size} 场 · 上限 {DEMO_SELECTION_LIMIT} 场
        </Trans>
      }
      primary={
        <Button
          variant="primary"
          size="sm"
          disabled={startingAnalysis}
          onClick={onAnalyseSelected}
        >
          <Plural value={selected.size} other="分析选中的 # 场" />
        </Button>
      }
    >
      <Button
        size="sm"
        variant="ghost"
        onClick={(event) => {
          // Return to the table's keyboard tab stop before this footer unmounts.
          event.currentTarget.closest('[data-library-table]')
            ?.querySelector<HTMLElement>('tbody tr[tabindex="0"]')?.focus();
          onClearSelection();
        }}
      >
        <Trans>取消选择</Trans>
      </Button>
      <Button
        size="sm"
        disabled={creatingProject}
        onClick={onCreateProject}
      >
        <Trans>用 Agent 创作</Trans>
      </Button>
      <OverflowMenu
        label={t`添加标签`}
        triggerLabel={<Trans>添加标签</Trans>}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] border border-neutral-400 text-text"
        items={[
          ...reviewTagList.map((tag) => ({
            id: tag.id,
            label: tag.name,
            disabled: tagBusy,
            onSelect: () => onAddTagToSelected(tag.id),
          })),
          {
            id: '__create-tag__',
            label: t`新建标签…`,
            separatorBefore: reviewTagList.length > 0,
            disabled: tagBusy,
            onSelect: onOpenCreateTag,
          },
        ]}
      />
      {reviewTagList.length > 0 ? (
        <OverflowMenu
          label={t`移除标签`}
          triggerLabel={<Trans>移除标签</Trans>}
          align="start"
          triggerClassName="h-[var(--h-ctl-sm)] border border-neutral-400 text-text"
          items={reviewTagList.map((tag) => ({
            id: `remove:${tag.id}`,
            label: tag.name,
            disabled: tagBusy,
            onSelect: () => onRemoveTagFromSelected(tag.id),
          }))}
        />
      ) : null}
      {/* No 「导出元数据」 here: the export is query-shaped (`/demos/export`
          takes the filters, not ids), so it lives on the filter strip where
          the filters are. A per-selection export would be a second wire. */}
      <Button size="sm" variant="danger" onClick={onDeleteSelected}>
        <Trans>删除记录</Trans>
      </Button>
    </SelectionBar>
  );
}
