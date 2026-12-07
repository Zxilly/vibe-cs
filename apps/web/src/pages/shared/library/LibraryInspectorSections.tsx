import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Plus, Tag, X } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

import { OverflowMenu } from '../../../design/layout';
import { Badge, Button, Input } from '../../../design/primitives';
import type { ReviewTag } from '../../../shared/desktop/dto';

export interface InspectorTagsSectionProps {
  readonly demoId: string;
  readonly demoRemark: string;
  readonly appliedTags: readonly ReviewTag[];
  readonly availableTags?: readonly ReviewTag[] | undefined;
  readonly onAddTag?: ((tagId: string) => void) | undefined;
  readonly onRemoveTag?: ((tagId: string) => void) | undefined;
  readonly onCreateTag?: ((name: string) => Promise<void>) | undefined;
  readonly updatingTags: boolean;
}

export function InspectorTagsSection({
  demoId,
  demoRemark,
  appliedTags,
  availableTags,
  onAddTag,
  onRemoveTag,
  onCreateTag,
  updatingTags,
}: InspectorTagsSectionProps) {
  const [creatingTag, setCreatingTag] = useState(false);
  const [newTagName, setNewTagName] = useState('');

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- resets inline tag creation draft when active demo changes
    setCreatingTag(false);
    setNewTagName('');
  }, [demoId, demoRemark]);

  const appliedIds = new Set(appliedTags.map((tag) => tag.id));
  const unappliedTags = (availableTags ?? []).filter((tag) => !appliedIds.has(tag.id));
  const canManageTags = onAddTag !== undefined || onRemoveTag !== undefined || onCreateTag !== undefined;
  if (!canManageTags && appliedTags.length === 0) return null;

  const trimmedTag = newTagName.trim();
  const duplicateTag = trimmedTag !== '' && (availableTags ?? []).some(
    (tag) => tag.name.trim().toLowerCase() === trimmedTag.toLowerCase(),
  );
  const submitNewTag = () => {
    if (trimmedTag === '' || duplicateTag || updatingTags || onCreateTag === undefined) return;
    void onCreateTag(trimmedTag).then(() => {
      setNewTagName('');
      setCreatingTag(false);
    }).catch(() => undefined);
  };

  return (
    <section className="border-t border-divider pt-3.5" data-inspector-tags="">
      <div className="mb-2 flex items-center justify-between gap-2">
        <h4 className="inline-flex items-center gap-1.5 font-heading text-xs font-medium tracking-caps text-neutral-600">
          <Tag className="size-3.5 text-neutral-500" aria-hidden="true" />
          <Trans>标签</Trans>
        </h4>
        {canManageTags ? (
          <div className="flex items-center gap-1">
            {onAddTag !== undefined && unappliedTags.length > 0 ? (
              <OverflowMenu
                label={t`为这场比赛添加标签`}
                triggerLabel={<Trans>添加标签</Trans>}
                triggerClassName="h-6 rounded-sm px-2 text-xs text-accent-700"
                items={unappliedTags.map((tag) => ({
                  id: tag.id,
                  label: tag.name,
                  disabled: updatingTags,
                  onSelect: () => onAddTag(tag.id),
                }))}
              />
            ) : null}
            {onCreateTag !== undefined ? (
              <Button
                size="xs"
                variant="ghost"
                disabled={updatingTags}
                onClick={() => {
                  setCreatingTag((open) => !open);
                  setNewTagName('');
                }}
              >
                <Plus size={12} aria-hidden="true" />
                <Trans>新建标签</Trans>
              </Button>
            ) : null}
          </div>
        ) : null}
      </div>

      {appliedTags.length > 0 ? (
        <div className="flex flex-wrap gap-1.5">
          {appliedTags.map((tag) => (
            <Badge key={tag.id} variant="accent" className="gap-1">
              <span>{tag.name}</span>
              {onRemoveTag === undefined ? null : (
                <Button
                  variant="ghost"
                  size="xs"
                  icon
                  disabled={updatingTags}
                  aria-label={t`移除标签 ${tag.name}`}
                  onClick={() => onRemoveTag(tag.id)}
                  className="-mr-1 size-4 rounded-sm border-0 text-current/80 hover:not-disabled:text-current"
                >
                  <X size={11} aria-hidden="true" />
                </Button>
              )}
            </Badge>
          ))}
        </div>
      ) : (
        <p className="text-xs text-neutral-600">
          <Trans>还没有标签</Trans>
        </p>
      )}

      {creatingTag ? (
        <div className="mt-2.5 flex flex-col gap-1.5">
          <div className="flex items-center gap-1.5">
            <Input
              size="sm"
              aria-label={t`新标签名称`}
              placeholder={t`输入标签名，按 Enter 创建`}
              value={newTagName}
              disabled={updatingTags}
              invalid={duplicateTag}
              onChange={(event) => setNewTagName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  submitNewTag();
                } else if (event.key === 'Escape') {
                  setCreatingTag(false);
                  setNewTagName('');
                }
              }}
            />
            <Button
              size="sm"
              variant="secondary"
              disabled={updatingTags || trimmedTag === '' || duplicateTag}
              onClick={submitNewTag}
            >
              <Trans>添加</Trans>
            </Button>
          </div>
          {duplicateTag ? (
            <p className="text-xs text-fail-text">
              <Trans>已有同名标签，可直接从「添加标签」选择。</Trans>
            </p>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

export interface InspectorRemarkSectionProps {
  readonly remark: string;
  readonly remarkDirty: boolean;
  readonly savingRemark: boolean;
  readonly onChange: (remark: string) => void;
  readonly onSave: (remark: string) => void;
}

export function InspectorRemarkSection({
  remark,
  remarkDirty,
  savingRemark,
  onChange,
  onSave,
}: InspectorRemarkSectionProps) {
  return (
    <section className="border-t border-divider pt-3.5">
      <h4 className="mb-2 font-heading text-xs font-medium tracking-caps text-neutral-600">
        <Trans>备注</Trans>
      </h4>
      <Input
        size="sm"
        aria-label={t`备注`}
        value={remark}
        disabled={savingRemark}
        placeholder={t`写下这场值得回头看的地方`}
        onChange={(event) => {
          onChange(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && remarkDirty && !savingRemark) {
            onSave(remark);
          }
        }}
      />
      {remarkDirty || savingRemark ? (
        <div className="mt-2 flex justify-end">
          <Button
            size="sm"
            variant="secondary"
            disabled={savingRemark}
            onClick={() => {
              onSave(remark);
            }}
          >
            <Trans>保存备注</Trans>
          </Button>
        </div>
      ) : null}
    </section>
  );
}

export function DetailRow({
  term,
  value,
  mono = false,
}: {
  term: ReactNode;
  value: string;
  mono?: boolean;
}) {
  return (
    <div className="grid grid-cols-[3.5rem_minmax(0,1fr)] items-baseline gap-2.5">
      <dt className="flex-none text-xs text-neutral-600">{term}</dt>
      <dd
        className={
          mono
            ? 'min-w-0 truncate font-mono text-xs tabular-nums text-text'
            : 'min-w-0 truncate text-xs font-medium text-text'
        }
        title={value}
      >
        {value}
      </dd>
    </div>
  );
}

export function CompactMetric({
  term,
  value,
  mono = false,
}: {
  term: ReactNode;
  value: string;
  mono?: boolean;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-neutral-600">{term}</dt>
      <dd
        className={
          mono
            ? 'min-w-0 truncate font-mono text-xs tabular-nums text-text'
            : 'min-w-0 truncate text-xs font-medium text-text'
        }
        title={value}
      >
        {value}
      </dd>
    </div>
  );
}
