import { t } from '@lingui/core/macro';
import { ChevronDown, ChevronRight, Ellipsis, Eye, Link2, LockKeyhole, Volume2 } from 'lucide-react';
import { useRef, useState } from 'react';
import type { ReactNode } from 'react';

import { Tooltip } from '../../../design/feedback';
import { OverflowMenu } from '../../../design/layout';
import { Button, Input, cn } from '../../../design/primitives';
import type { TimelineTrack } from '../../../shared/desktop/dto';
import type { TrackAudioProperty } from '../trackAudioEditing';
import { TimelineTrackAudioControls } from './TimelineTrackAudio';
import type { RenderedTrack } from './types';

export function TimelineTrackHead({ icon, targetLabel = '', label, controls, track, readOnly = true, removable = false, renamable = false, canMoveUp = false, canMoveDown = false, targeted = false, syncLocked = false, syncLockVisible = true, collapsed = false, showAutomationControls = false, timelineTimeSeconds = 0, fps = 60, automationProperty = 'volume', onReplaceTrack, onRemoveTrack, onMoveTrack, onTargetTrack, onToggleSyncLock, onToggleCollapse, onAutomationPropertyChange }: {
  readonly icon: ReactNode;
  readonly targetLabel?: string | undefined;
  readonly label: string;
  readonly controls: RenderedTrack['controls'];
  readonly track?: TimelineTrack | undefined;
  readonly readOnly?: boolean | undefined;
  readonly removable?: boolean | undefined;
  readonly renamable?: boolean | undefined;
  readonly canMoveUp?: boolean | undefined;
  readonly canMoveDown?: boolean | undefined;
  readonly targeted?: boolean | undefined;
  readonly syncLocked?: boolean | undefined;
  readonly syncLockVisible?: boolean | undefined;
  readonly collapsed?: boolean | undefined;
  readonly showAutomationControls?: boolean | undefined;
  readonly timelineTimeSeconds?: number | undefined;
  readonly fps?: number | undefined;
  readonly automationProperty?: TrackAudioProperty | undefined;
  readonly onReplaceTrack?: ((track: TimelineTrack) => void) | undefined;
  readonly onRemoveTrack?: ((trackId: string) => void) | undefined;
  readonly onMoveTrack?: ((trackId: string, direction: -1 | 1) => void) | undefined;
  readonly onTargetTrack?: ((trackId: string, kind: TimelineTrack['kind']) => void) | undefined;
  readonly onToggleSyncLock?: ((trackId: string, kind: TimelineTrack['kind'], allOfKind: boolean) => void) | undefined;
  readonly onToggleCollapse?: (() => void) | undefined;
  readonly onAutomationPropertyChange?: ((property: TrackAudioProperty) => void) | undefined;
}) {
  const [nameDraft, setNameDraft] = useState<string | null>(null);
  const cancelRenameRef = useRef(false);
  const commitRename = () => {
    if (cancelRenameRef.current) {
      cancelRenameRef.current = false;
      setNameDraft(null);
      return;
    }
    const name = nameDraft?.trim() ?? '';
    setNameDraft(null);
    if (track !== undefined && name !== '' && name !== track.name) onReplaceTrack?.({ ...track, name });
  };
  return (
    <div className={cn(
      'sticky left-0 z-30 min-w-0 gap-1 border-r border-divider bg-bg pl-10 pr-2 text-xs font-medium',
      track !== undefined && !collapsed ? 'grid grid-cols-[20px_28px_minmax(0,1fr)] content-center' : 'flex',
      controls === 'audio' && !collapsed && showAutomationControls ? 'items-start pb-7 pt-1' : 'items-center py-1',
    )}>
      {track === undefined ? null : (
        <Button
          variant="ghost"
          size="xs"
          icon
          className="size-5 rounded-sm text-neutral-500"
          aria-label={collapsed ? t`展开轨道 ${label}` : t`折叠轨道 ${label}`}
          aria-expanded={!collapsed}
          onClick={onToggleCollapse}
        >
          {collapsed ? <ChevronRight className="size-3" aria-hidden="true" /> : <ChevronDown className="size-3" aria-hidden="true" />}
        </Button>
      )}
      {controls === 'none' ? (
        <span className="flex-none text-neutral-600">{icon}</span>
      ) : (
        <Button
          variant={targeted ? 'primary' : 'secondary'}
          size="sm"
          className={cn(
            'w-7 flex-none rounded-sm px-0 font-mono text-xs font-semibold',
            targeted ? 'border-accent-600 bg-accent-600 text-bg hover:not-disabled:bg-accent-600' : 'border-divider bg-bg text-neutral-500',
          )}
          aria-label={t`设为目标轨道 ${label}`}
          aria-pressed={targeted}
          disabled={track?.locked === true}
          onClick={() => track === undefined ? undefined : onTargetTrack?.(
            track.id,
            controls === 'video'
              ? 'video'
              : controls === 'audio'
                ? 'audio'
                : controls === 'caption'
                  ? 'caption'
                  : 'text',
          )}
        >
          {targetLabel}
        </Button>
      )}
      {nameDraft !== null ? (
        <Input
          autoFocus
          size="xs"
          ground="bg"
          className="min-w-0 flex-1 border-accent-400 px-1"
          aria-label={t`轨道名称`}
          value={nameDraft}
          onChange={(event) => setNameDraft(event.currentTarget.value)}
          onBlur={commitRename}
          onKeyDown={(event) => {
            if (event.key === 'Enter') event.currentTarget.blur();
            else if (event.key === 'Escape') {
              cancelRenameRef.current = true;
              event.currentTarget.blur();
            }
          }}
        />
      ) : renamable && track !== undefined ? (
        <Tooltip content={readOnly || track.locked ? t`轨道当前只读` : t`双击、Enter 或 F2 重命名轨道`} side="top" wrap wrapFocusable={readOnly || track.locked} wrapClassName="min-w-0 flex-1">
          <Button
            variant="ghost"
            size="xs"
            className="block h-auto w-full min-w-0 truncate rounded-none border-0 px-0 text-left font-sans font-medium text-text outline-none hover:not-disabled:bg-transparent active:not-disabled:bg-transparent focus-visible:ring-1 focus-visible:ring-accent-500 disabled:pointer-events-none disabled:opacity-100"
            aria-label={t`重命名轨道 ${track.name}`}
            disabled={readOnly || track.locked}
            onDoubleClick={() => setNameDraft(track.name)}
            onKeyDown={(event) => {
              if (event.key !== 'Enter' && event.key !== 'F2') return;
              event.preventDefault();
              setNameDraft(track.name);
            }}
          >{label}</Button>
        </Tooltip>
      ) : <span className="min-w-0 flex-1 truncate">{label}</span>}
      {track === undefined ? null : (
        <span className={cn('col-span-2 col-start-2 flex-none items-center text-neutral-500', collapsed ? 'hidden' : 'flex')}>
          {controls === 'none' || !syncLockVisible ? null : (
            <Tooltip
              content={t`同步锁定：Story 插入、波纹删除、提取和波纹裁切时一起移动；Shift 点击切换同类轨道`}
              side="top"
            >
              <Button
                variant="ghost"
                size="xs"
                icon
                className={cn('size-5 rounded-sm text-neutral-500', syncLocked && 'text-accent-700')}
                aria-label={t`切换同步锁定 ${label}`}
                aria-pressed={syncLocked}
                onClick={(event) => onToggleSyncLock?.(track.id, track.kind, event.shiftKey)}
              >
                <Link2 className="size-3" aria-hidden="true" />
              </Button>
            </Tooltip>
          )}
          {controls === 'none' ? null : (
            <Button
              variant="ghost"
              size="xs"
              icon
              className={cn(
                'size-5 rounded-sm text-neutral-500',
                (controls === 'audio' ? track.muted : track.hidden) && 'text-fail-text',
              )}
              aria-label={controls === 'audio' ? t`切换轨道静音` : t`切换视频轨道显示`}
              aria-pressed={controls === 'audio' ? track.muted : !track.hidden}
              disabled={readOnly}
              onClick={() => onReplaceTrack?.(controls === 'audio'
                ? { ...track, muted: !track.muted }
                : { ...track, hidden: !track.hidden })}
            >
              {controls === 'audio' ? <Volume2 className="size-3" aria-hidden="true" /> : <Eye className="size-3" aria-hidden="true" />}
            </Button>
          )}
          {controls !== 'audio' ? null : (
            <Tooltip content={track.solo ? t`关闭 Solo` : t`Solo：只监听所有已 Solo 的音频轨`} side="top" wrap wrapFocusable={readOnly}>
              <Button
                variant="ghost"
                size="xs"
                icon
                className={cn('size-5 rounded-sm font-mono text-xs text-neutral-500 disabled:pointer-events-none', track.solo && 'bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100')}
                aria-label={t`切换 Solo ${track.name}`}
                aria-pressed={track.solo}
                disabled={readOnly}
                onClick={() => onReplaceTrack?.({ ...track, solo: !track.solo })}
              >S</Button>
            </Tooltip>
          )}
          <Button
            variant="ghost"
            size="xs"
            icon
            className={cn('size-5 rounded-sm text-neutral-500', track.locked && 'text-accent-700')}
            aria-label={t`切换轨道锁定`}
            aria-pressed={track.locked}
            disabled={readOnly}
            onClick={() => onReplaceTrack?.({ ...track, locked: !track.locked })}
          >
            <LockKeyhole className="size-3" aria-hidden="true" />
          </Button>
          {removable ? (
            <OverflowMenu
              label={t`轨道操作 ${track.name}`}
              triggerLabel={<Ellipsis className="size-3" aria-hidden="true" />}
              align="start"
              triggerClassName="h-5 gap-0.5 rounded-sm px-1 text-neutral-500 hover:bg-neutral-100"
              items={[
                { id: 'move-up', label: t`上移轨道`, disabled: readOnly || track.locked || !canMoveUp, onSelect: () => onMoveTrack?.(track.id, -1) },
                { id: 'move-down', label: t`下移轨道`, disabled: readOnly || track.locked || !canMoveDown, onSelect: () => onMoveTrack?.(track.id, 1) },
                { id: 'delete', label: t`删除轨道`, tone: 'destructive', separatorBefore: true, disabled: readOnly || track.locked, onSelect: () => onRemoveTrack?.(track.id) },
              ]}
            />
          ) : null}
        </span>
      )}
      {track === undefined || controls !== 'audio' || collapsed || !showAutomationControls ? null : (
        <TimelineTrackAudioControls
          track={track}
          timelineTimeSeconds={timelineTimeSeconds}
          fps={fps}
          property={automationProperty}
          readOnly={readOnly || track.locked}
          onPropertyChange={(property) => onAutomationPropertyChange?.(property)}
          onReplaceTrack={(replacement) => onReplaceTrack?.(replacement)}
        />
      )}
    </div>
  );
}
