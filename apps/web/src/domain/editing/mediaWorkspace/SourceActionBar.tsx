import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Link2, Trash2 } from 'lucide-react';

import { Tooltip } from '../../../design/feedback';
import { Button, cn } from '../../../design/primitives';
import type { MediaAsset } from '../../../shared/desktop/dto';
import { AssetProxyButton } from './ProjectMediaListSection';
import { formatSourceTime } from './mediaWorkspaceHelpers';
import type {
  ProjectMediaItem,
  ProjectSourcePatch,
  ProjectSourcePatchTargets,
  ProjectSourceRange,
} from './types';

export function SourceActionBar({
  selected,
  selectedSourceAsset,
  selectedSourceDetail,
  selectedSourceRange,
  selectedSourcePatch,
  selectedSourcePatchTargets,
  readOnly,
  busy,
  relinkAvailable,
  relinkDisabledReason,
  canEditSource,
  sourceEditDisabledReason,
  canReplaceSource,
  generatingProxyAssetId,
  onSetSourcePatch,
  onRequestRecording,
  onRelink,
  onOpenDeleteDialog,
  onGenerateProxy,
  onInsert,
  onOverwrite,
  onReplace,
}: {
  readonly selected: ProjectMediaItem | null;
  readonly selectedSourceAsset: MediaAsset | null;
  readonly selectedSourceDetail: string | null;
  readonly selectedSourceRange: ProjectSourceRange;
  readonly selectedSourcePatch: ProjectSourcePatch;
  readonly selectedSourcePatchTargets: ProjectSourcePatchTargets;
  readonly readOnly: boolean;
  readonly busy: boolean;
  readonly relinkAvailable: boolean;
  readonly relinkDisabledReason: string | undefined;
  readonly canEditSource: boolean;
  readonly sourceEditDisabledReason: string | undefined;
  readonly canReplaceSource: boolean;
  readonly generatingProxyAssetId: string | null;
  readonly onSetSourcePatch: (patch: ProjectSourcePatch) => void;
  readonly onRequestRecording: (clipId: string) => void;
  readonly onRelink: (asset: MediaAsset) => void;
  readonly onOpenDeleteDialog: (asset: MediaAsset) => void;
  readonly onGenerateProxy: (asset: MediaAsset) => void;
  readonly onInsert: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onOverwrite: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onReplace: (asset: MediaAsset, sourceRange: ProjectSourceRange) => void;
}) {
  return (
    <div className="border-t border-divider bg-bg p-1">
      {selected === null ? null : (
        <div className="mb-1 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5 px-1 font-mono text-xs text-neutral-600">
          <span className="min-w-0 flex-1 truncate" title={selectedSourceDetail ?? undefined}>{selectedSourceDetail}</span>
          <span className="whitespace-nowrap"><Trans>入点 {formatSourceTime(selectedSourceRange.sourceIn)} · 出点 {formatSourceTime(selectedSourceRange.sourceOut)}</Trans></span>
        </div>
      )}
      {(selected?.state === 'planned' || selected?.state === 'stale') && selected.timelineClip !== null ? (
        <Button
          className="w-full"
          size="sm"
          variant="secondary"
          disabled={readOnly || busy}
          aria-label={t`录制片段 ${selected.name}`}
          onClick={() => {
            if (selected.timelineClip !== null) onRequestRecording(selected.timelineClip.id);
          }}
        >
          <Trans>录制此片段</Trans>
        </Button>
      ) : selectedSourceAsset === null ? (
        <p className="truncate px-0.5 py-2 text-xs text-neutral-500">
          {selected?.state === 'recorded' ? t`该片段缺少可解析的素材记录。` : t`选择导入素材可插入或覆盖。`}
        </p>
      ) : selected?.timelineClip != null && selectedSourceAsset.metadata_status.status === 'unavailable' ? (
        <div className="flex h-full items-center gap-1">
          <p className="min-w-0 flex-1 truncate text-xs text-fail-text">
            <Trans>源文件不可用，请重新定位。</Trans>
          </p>
          <Button
            size="sm"
            variant="secondary"
            disabled={!relinkAvailable || busy}
            aria-label={t`重新定位素材 ${selectedSourceAsset.name}`}
            onClick={() => onRelink(selectedSourceAsset)}
          >
            <Link2 className="size-3.5" aria-hidden="true" />
            <Trans>重新定位</Trans>
          </Button>
          <AssetProxyButton
            asset={selectedSourceAsset}
            generating={generatingProxyAssetId === selectedSourceAsset.id}
            busy={busy}
            onGenerate={onGenerateProxy}
          />
        </div>
      ) : (
        <div>
          <div className="mb-0.5 flex min-w-0 items-center gap-0.5">
            {selected?.kind === 'video' ? (
              <Button
                size="xs"
                variant="secondary"
                className={cn(
                  'min-w-6 rounded-sm px-1 font-mono font-semibold',
                  selectedSourcePatch.video
                    ? 'border-accent-500 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100'
                    : 'border-divider text-neutral-600',
                )}
                aria-label={t`包含源视频`}
                aria-pressed={selectedSourcePatch.video}
                onClick={() => onSetSourcePatch({ ...selectedSourcePatch, video: !selectedSourcePatch.video })}
              >V</Button>
            ) : null}
            {selectedSourceAsset.has_audio ? (
              <Button
                size="xs"
                variant="secondary"
                className={cn(
                  'min-w-6 rounded-sm px-1 font-mono font-semibold',
                  selectedSourcePatch.audio
                    ? 'border-accent-500 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100'
                    : 'border-divider text-neutral-600',
                )}
                aria-label={t`包含源音频`}
                aria-pressed={selectedSourcePatch.audio}
                onClick={() => onSetSourcePatch({ ...selectedSourcePatch, audio: !selectedSourcePatch.audio })}
              >A</Button>
            ) : null}
            <p className="min-w-0 flex-1 truncate text-xs text-neutral-500">
              {selectedSourcePatch.video ? `V → ${selectedSourcePatchTargets.video ?? t`无视频目标`}` : null}
              {selectedSourcePatch.video && selectedSourcePatch.audio ? ' · ' : null}
              {selectedSourcePatch.audio ? `A → ${selectedSourcePatchTargets.audio ?? t`无音频目标`}` : null}
              {!selectedSourcePatch.video && !selectedSourcePatch.audio ? t`未启用源声道` : null}
            </p>
            <Tooltip content={relinkDisabledReason ?? t`重新定位源文件`} side="top" wrap wrapFocusable={!relinkAvailable || busy}>
              <Button
                size="sm"
                icon
                variant="ghost"
                disabled={!relinkAvailable || busy}
                aria-label={t`重新定位素材 ${selectedSourceAsset.name}`}
                onClick={() => onRelink(selectedSourceAsset)}
              >
                <Link2 className="size-3.5" aria-hidden="true" />
              </Button>
            </Tooltip>
            {selected?.timelineClip !== null ? null : (
              <Tooltip content={busy ? t`上一个操作还在进行，请稍候` : t`从项目移除素材`} side="top" wrap wrapFocusable={busy}>
                <Button
                  className="text-fail-text"
                  size="sm"
                  icon
                  variant="ghost"
                  disabled={busy}
                  aria-label={t`从项目移除素材 ${selectedSourceAsset.name}`}
                  onClick={() => onOpenDeleteDialog(selectedSourceAsset)}
                >
                  <Trash2 className="size-3.5" aria-hidden="true" />
                </Button>
              </Tooltip>
            )}
            <AssetProxyButton
              asset={selectedSourceAsset}
              generating={generatingProxyAssetId === selectedSourceAsset.id}
              busy={busy}
              compact
              onGenerate={onGenerateProxy}
            />
          </div>
          <div className="flex items-center gap-1.5">
            <Button
              className="flex-1"
              grow
              size="sm"
              variant="secondary"
              disabled={!canEditSource}
              disabledReason={sourceEditDisabledReason}
              aria-label={t`在播放头插入 ${selectedSourceAsset.name}`}
              onClick={() => onInsert(selectedSourceAsset, selectedSourceRange, selectedSourcePatch)}
            >
              <Trans>插入</Trans>
              <span className="text-xs text-neutral-500">,</span>
            </Button>
            <Button
              className="flex-1"
              grow
              size="sm"
              variant="secondary"
              disabled={!canEditSource}
              disabledReason={sourceEditDisabledReason}
              aria-label={t`在播放头覆盖 ${selectedSourceAsset.name}`}
              onClick={() => onOverwrite(selectedSourceAsset, selectedSourceRange, selectedSourcePatch)}
            >
              <Trans>覆盖</Trans>
              <span className="text-xs text-neutral-500">.</span>
            </Button>
            <Tooltip content={canReplaceSource
              ? t`保留所选片段的时间位置、时长、效果和关键帧，只替换源素材`
              : t`需要先选择兼容片段，并确保源入点之后有足够素材`} side="top">
              <span className="flex-1">
                <Button
                  className="w-full"
                  size="sm"
                  variant="secondary"
                  disabled={!canReplaceSource}
                  aria-label={t`用 ${selectedSourceAsset.name} 替换所选片段`}
                  onClick={() => onReplace(selectedSourceAsset, selectedSourceRange)}
                >
                  <Trans>替换</Trans>
                </Button>
              </span>
            </Tooltip>
          </div>
        </div>
      )}
    </div>
  );
}
