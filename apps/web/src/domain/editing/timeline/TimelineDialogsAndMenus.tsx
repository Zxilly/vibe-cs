import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useLayoutEffect, useRef } from 'react';
import type { ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { Dialog, Drawer, toast } from '../../../design/feedback';
import {
  Button,
  Checkbox,
  Input,
  MenuItem,
  Textarea,
  cn,
  menuSeparatorClass,
  menuSurfaceVariants,
} from '../../../design/primitives';
import { formatMillisecondTimecode } from '../../../design/timeline/timeScale';
import type { EditingDocument, EditorMarker, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { MarkerEditorFields, normalizeEditorMarker } from '../MarkerEditorFields';
import type { TimelinePasteAttributeSelection } from '../timelinePasteAttributes';
import { clampContextMenuPosition } from './helpers';
import type {
  ClipContextMenuState,
  PendingDestructiveAction,
  TimelineTextDraft,
} from './types';

export interface TimelineDialogsAndMenusProps {
  readonly document: EditingDocument;
  readonly selectedClipIds: readonly string[];
  readonly selectedClips: readonly TimelineClip[];
  readonly editableSelectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly nestedSequenceName: string | null;
  readonly canCreateNestedSequence: boolean;
  readonly onNestedSequenceNameChange: (name: string | null) => void;
  readonly onCreateNestedSequence?: ((clipIds: readonly string[], name: string) => void) | undefined;
  readonly pasteAttributesOpen: boolean;
  readonly canPasteAttributes: boolean;
  readonly pasteAttributeSource: TimelineClip | null;
  readonly pasteAttributeSelection: TimelinePasteAttributeSelection;
  readonly onPasteAttributeSelectionChange: (
    updater: (current: TimelinePasteAttributeSelection) => TimelinePasteAttributeSelection,
  ) => void;
  readonly onApplyPasteAttributes: () => void;
  readonly onClosePasteAttributes: () => void;
  readonly textDraft: TimelineTextDraft | null;
  readonly onTextDraftChange: (draft: TimelineTextDraft | null) => void;
  readonly onInsertTextClip: () => void;
  readonly clipContextMenu: ClipContextMenuState | null;
  readonly onCloseClipContextMenu: () => void;
  readonly canAddEdit: boolean;
  readonly canCopy: boolean;
  readonly canDuplicate: boolean;
  readonly canToggleClipEnabled: boolean;
  readonly canDelete: boolean;
  readonly onInspectClip: (clipId: string) => void;
  readonly onAddEdit: () => void;
  readonly onCopySelected: () => void;
  readonly onDuplicateSelected: () => void;
  readonly onToggleSelectedClipEnabled: () => void;
  readonly onDeleteSelected: () => void;
  readonly pendingDestructive: PendingDestructiveAction | null;
  readonly onClosePendingDestructive: () => void;
  readonly onRemoveTrack: (trackId: string) => void;
  readonly onClearRenderPreviews?: (() => void) | undefined;
  readonly markerDraft: EditorMarker | null;
  readonly onMarkerDraftChange: (marker: EditorMarker | null) => void;
  readonly onReplaceMarkers: (markers: readonly EditorMarker[]) => void;
  readonly onClearSelectedMarker: () => void;
}

export function TimelineDialogsAndMenus({
  document,
  selectedClipIds,
  selectedClips,
  editableSelectedTrackGroups,
  nestedSequenceName,
  canCreateNestedSequence,
  onNestedSequenceNameChange,
  onCreateNestedSequence,
  pasteAttributesOpen,
  canPasteAttributes,
  pasteAttributeSource,
  pasteAttributeSelection,
  onPasteAttributeSelectionChange,
  onApplyPasteAttributes,
  onClosePasteAttributes,
  textDraft,
  onTextDraftChange,
  onInsertTextClip,
  clipContextMenu,
  onCloseClipContextMenu,
  canAddEdit,
  canCopy,
  canDuplicate,
  canToggleClipEnabled,
  canDelete,
  onInspectClip,
  onAddEdit,
  onCopySelected,
  onDuplicateSelected,
  onToggleSelectedClipEnabled,
  onDeleteSelected,
  pendingDestructive,
  onClosePendingDestructive,
  onRemoveTrack,
  onClearRenderPreviews,
  markerDraft,
  onMarkerDraftChange,
  onReplaceMarkers,
  onClearSelectedMarker,
}: TimelineDialogsAndMenusProps) {
  return (
    <>
      <Dialog
        open={nestedSequenceName !== null}
        title={<Trans>创建嵌套序列</Trans>}
        confirmLabel={<Trans>创建并打开</Trans>}
        confirmDisabled={nestedSequenceName === null || nestedSequenceName.trim() === '' || !canCreateNestedSequence}
        onConfirm={() => {
          if (nestedSequenceName === null || !canCreateNestedSequence) return;
          const name = nestedSequenceName.trim();
          onNestedSequenceNameChange(null);
          onCreateNestedSequence?.(selectedClipIds, name);
        }}
        onClose={() => onNestedSequenceNameChange(null)}
      >
        <label className="flex flex-col gap-1 text-xs">
          <Trans>序列名称</Trans>
          <Input
            autoFocus
            size="sm"
            ground="bg"
            maxLength={200}
            value={nestedSequenceName ?? ''}
            onChange={(event) => onNestedSequenceNameChange(event.currentTarget.value)}
          />
        </label>
        <p className="mt-2 text-base text-neutral-500"><Trans>将所选片段合并为嵌套片段，双击可继续编辑。</Trans></p>
      </Dialog>

      <Dialog
        open={pasteAttributesOpen}
        title={<Trans>选择性粘贴属性</Trans>}
        confirmLabel={<Trans>粘贴属性</Trans>}
        confirmDisabled={!canPasteAttributes || !Object.values(pasteAttributeSelection).some(Boolean)}
        onConfirm={onApplyPasteAttributes}
        onClose={onClosePasteAttributes}
      >
        <p className="mb-2 text-xs text-neutral-600"><Trans>源：</Trans>{pasteAttributeSource?.name ?? '—'} · <Trans>目标片段：</Trans>{editableSelectedTrackGroups.reduce((count, group) => count + group.clips.length, 0)}</p>
        <div className="grid grid-cols-2 gap-2">
          {([
            ['transform', t`变换`],
            ['effects', t`效果`],
            ['keyframes', t`关键帧`],
            ['transitions', t`转场`],
            ['audio', t`音量与声像`],
          ] as const).map(([key, label]) => (
            <div key={key} className="rounded-md border border-divider px-2.5 py-2">
              <Checkbox
                size="sm"
                className="text-xs"
                checked={pasteAttributeSelection[key]}
                onChange={(checked) => {
                  onPasteAttributeSelectionChange((current) => ({ ...current, [key]: checked }));
                }}
              >
                {label}
              </Checkbox>
            </div>
          ))}
        </div>
      </Dialog>

      <Drawer
        open={textDraft !== null}
        title={textDraft?.kind === 'caption' ? <Trans>添加字幕</Trans> : <Trans>添加文字</Trans>}
        description={textDraft === null ? undefined : formatMillisecondTimecode(textDraft.start)}
        width="standard"
        onClose={() => onTextDraftChange(null)}
        footer={textDraft === null ? undefined : (
          <>
            <Button size="sm" variant="secondary" onClick={() => onTextDraftChange(null)}><Trans>取消</Trans></Button>
            <Button
              size="sm"
              variant="primary"
              disabled={textDraft.content.trim() === '' || textDraft.duration < 1 / document.fps}
              onClick={onInsertTextClip}
            >
              {textDraft.kind === 'caption' ? <Trans>添加字幕</Trans> : <Trans>添加文字</Trans>}
            </Button>
          </>
        )}
      >
        {textDraft === null ? <span /> : (
          <div className="space-y-3">
            <label className="flex flex-col gap-1 text-xs">
              {textDraft.kind === 'caption' ? <Trans>字幕内容</Trans> : <Trans>文字内容</Trans>}
              <Textarea
                autoFocus
                rows={4}
                maxLength={1_000}
                className="bg-bg text-sm"
                value={textDraft.content}
                onChange={(event) => onTextDraftChange({ ...textDraft, content: event.currentTarget.value })}
              />
            </label>
            <label className="flex flex-col gap-1 text-xs">
              <Trans>持续时间（秒）</Trans>
              <Input
                size="sm"
                ground="bg"
                mono
                type="number"
                min={1 / document.fps}
                max={textDraft.maximumDuration}
                step={1 / document.fps}
                value={textDraft.duration}
                onChange={(event) => onTextDraftChange({ ...textDraft, duration: Number(event.currentTarget.value) })}
              />
            </label>
            <p className="text-base text-neutral-500">
              {textDraft.kind === 'caption'
                ? <Trans>字幕会显示在独立字幕轨中，可前后导航、编辑样式并导出为 SRT。</Trans>
                : <Trans>创建后双击时间轴中的文字片段，可调整字体、颜色、位置和关键帧。</Trans>}
            </p>
          </div>
        )}
      </Drawer>

      {clipContextMenu === null ? null : (
        <ClipContextMenuPortal x={clipContextMenu.x} y={clipContextMenu.y} label={t`片段右键菜单`}>
          <MenuItem
            role="menuitem"
            size="compact"
            onClick={() => {
              const targetId = clipContextMenu.clipId;
              onCloseClipContextMenu();
              onInspectClip(targetId);
            }}
          >
            <Trans>查看片段详情</Trans>
          </MenuItem>
          <MenuItem
            role="menuitem"
            size="compact"
            disabled={!canAddEdit}
            onClick={() => {
              onCloseClipContextMenu();
              onAddEdit();
            }}
          >
            <Trans>在播放头分割</Trans>
          </MenuItem>
          <MenuItem
            role="menuitem"
            size="compact"
            disabled={!canCopy}
            onClick={() => {
              onCloseClipContextMenu();
              onCopySelected();
            }}
          >
            <Trans>复制片段</Trans>
          </MenuItem>
          <MenuItem
            role="menuitem"
            size="compact"
            disabled={!canDuplicate}
            onClick={() => {
              onCloseClipContextMenu();
              onDuplicateSelected();
            }}
          >
            <Trans>在播放头复制</Trans>
          </MenuItem>
          <MenuItem
            role="menuitem"
            size="compact"
            disabled={!canToggleClipEnabled}
            onClick={() => {
              onCloseClipContextMenu();
              onToggleSelectedClipEnabled();
            }}
          >
            {selectedClips.some((clip) => !clip.placement.enabled) ? <Trans>启用片段</Trans> : <Trans>禁用片段</Trans>}
          </MenuItem>
          <div role="separator" className={menuSeparatorClass} />
          <MenuItem
            role="menuitem"
            size="compact"
            tone="destructive"
            disabled={!canDelete}
            onClick={() => {
              onCloseClipContextMenu();
              onDeleteSelected();
            }}
          >
            <Trans>删除所选片段</Trans>
          </MenuItem>
        </ClipContextMenuPortal>
      )}

      <Dialog
        open={pendingDestructive !== null}
        tone="destructive"
        title={pendingDestructive?.kind === 'remove_track'
          ? <Trans>删除轨道「{pendingDestructive.track.name}」？</Trans>
          : <Trans>删除已渲染预览文件？</Trans>}
        confirmLabel={pendingDestructive?.kind === 'remove_track' ? <Trans>删除轨道</Trans> : <Trans>删除预览文件</Trans>}
        onConfirm={() => {
          if (pendingDestructive === null) return;
          const action = pendingDestructive;
          onClosePendingDestructive();
          if (action.kind === 'remove_track') {
            onRemoveTrack(action.track.id);
            toast.info(t`已删除轨道「${action.track.name}」`, {
              description: t`可按 Ctrl/Cmd+Z 撤销。`,
            });
          } else {
            onClearRenderPreviews?.();
          }
        }}
        onClose={onClosePendingDestructive}
      >
        <p>
          {pendingDestructive?.kind === 'remove_track' ? (
            <Trans>轨道内包含 {pendingDestructive.track.clips.length} 个片段，会随轨道一起移除。删除后可按 Ctrl/Cmd+Z 撤销。</Trans>
          ) : (
            <Trans>将删除 {pendingDestructive?.count ?? 0} 个时间轴预览缓存文件以释放空间。</Trans>
          )}
        </p>
      </Dialog>

      <Drawer
        open={markerDraft !== null}
        title={<Trans>编辑标记</Trans>}
        description={markerDraft === null ? undefined : formatMillisecondTimecode(markerDraft.time)}
        width="standard"
        onClose={() => onMarkerDraftChange(null)}
        footer={markerDraft === null ? undefined : (
          <>
            <Button
              size="sm"
              variant="danger"
              onClick={() => {
                onReplaceMarkers(document.markers.filter((marker) => marker.id !== markerDraft.id));
                onClearSelectedMarker();
                onMarkerDraftChange(null);
              }}
            >
              <Trans>删除标记</Trans>
            </Button>
            <Button
              size="sm"
              variant="primary"
              disabled={markerDraft.label.trim() === ''}
              onClick={() => {
                onReplaceMarkers(document.markers.map((marker) => marker.id === markerDraft.id
                  ? normalizeEditorMarker(markerDraft, document.duration_seconds, document.fps)
                  : marker));
                onMarkerDraftChange(null);
              }}
            >
              <Trans>保存标记</Trans>
            </Button>
          </>
        )}
      >
        {markerDraft === null ? <span /> : (
          <MarkerEditorFields marker={markerDraft} durationSeconds={document.duration_seconds} fps={document.fps} onChange={onMarkerDraftChange} />
        )}
      </Drawer>
    </>
  );
}

function ClipContextMenuPortal({ x, y, label, children }: {
  readonly x: number;
  readonly y: number;
  readonly label: string;
  readonly children: ReactNode;
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  const initial = clampContextMenuPosition(x, y, 200, 240);

  useLayoutEffect(() => {
    const element = menuRef.current;
    if (element === null) return;
    const rect = element.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const next = clampContextMenuPosition(x, y, rect.width, rect.height);
    element.style.left = `${next.left}px`;
    element.style.top = `${next.top}px`;
  }, [x, y]);

  const menu = (
    <div
      ref={menuRef}
      role="menu"
      aria-label={label}
      className={cn(menuSurfaceVariants(), 'fixed z-[55] max-h-[calc(100vh-1rem)] min-w-44 overflow-y-auto')}
      style={{ left: initial.left, top: initial.top }}
      onPointerDown={(event) => event.stopPropagation()}
    >
      {children}
    </div>
  );

  return typeof document === 'undefined' ? menu : createPortal(menu, document.body);
}
