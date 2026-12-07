import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { Alert, Dialog } from '../../../design/feedback';
import { Checkbox, Input, NativeSelect } from '../../../design/primitives';
import type { MediaAsset, MulticamSyncMethod } from '../../../shared/desktop/dto';
import type { AutomateToSequenceRequest, CreateMulticamRequest } from './types';

export function AutomateSequenceDialog({
  open,
  automateAssets,
  selection,
  ordering,
  placement,
  method,
  transitions,
  sequenceMarkerCount,
  onSelectionChange,
  onOrderingChange,
  onPlacementChange,
  onMethodChange,
  onTransitionsChange,
  onConfirm,
  onClose,
}: {
  readonly open: boolean;
  readonly automateAssets: readonly MediaAsset[];
  readonly selection: readonly string[];
  readonly ordering: 'project' | 'selection';
  readonly placement: 'sequential' | 'markers';
  readonly method: 'insert' | 'overwrite';
  readonly transitions: boolean;
  readonly sequenceMarkerCount: number;
  readonly onSelectionChange: (updater: (current: readonly string[]) => readonly string[]) => void;
  readonly onOrderingChange: (value: 'project' | 'selection') => void;
  readonly onPlacementChange: (value: 'sequential' | 'markers') => void;
  readonly onMethodChange: (value: 'insert' | 'overwrite') => void;
  readonly onTransitionsChange: (value: boolean) => void;
  readonly onConfirm: (request: AutomateToSequenceRequest) => void;
  readonly onClose: () => void;
}) {
  return (
    <Dialog
      open={open}
      title={<Trans>批量组接到序列</Trans>}
      confirmLabel={<Trans>组接</Trans>}
      confirmDisabled={selection.length === 0 || (placement === 'markers' && sequenceMarkerCount < selection.length)}
      onConfirm={() => {
        const selectedIds = new Set(selection);
        const ordered = ordering === 'selection'
          ? selection.flatMap((id) => automateAssets.find((asset) => asset.id === id) ?? [])
          : automateAssets.filter((asset) => selectedIds.has(asset.id));
        onConfirm({
          assets: ordered,
          placement,
          method,
          applyDefaultTransitions: placement === 'sequential' && transitions,
        });
        onClose();
      }}
      onClose={onClose}
    >
      <div className="space-y-3 text-sm">
        <fieldset className="space-y-1.5">
          <legend className="text-xs font-semibold"><Trans>素材</Trans></legend>
          {automateAssets.map((asset) => {
            const index = selection.indexOf(asset.id);
            return <div key={asset.id} className="flex items-center gap-2">
              <Checkbox
                size="sm"
                className="min-w-0 flex-1 text-sm"
                checked={index >= 0}
                onChange={(checked) => {
                  onSelectionChange((current) => checked
                    ? [...current, asset.id]
                    : current.filter((id) => id !== asset.id));
                }}
              >
                <span className="block truncate">{asset.name}</span>
              </Checkbox>
              {index < 0 ? null : <span className="font-mono text-xs tabular-nums text-neutral-500">#{index + 1}</span>}
            </div>;
          })}
        </fieldset>
        <label className="flex flex-col gap-1 text-xs">
          <Trans>排序</Trans>
          <NativeSelect size="sm" value={ordering} onChange={(event) => onOrderingChange(event.currentTarget.value as typeof ordering)}>
            <option value="project"><Trans>项目素材顺序</Trans></option>
            <option value="selection"><Trans>选择顺序</Trans></option>
          </NativeSelect>
        </label>
        <label className="flex flex-col gap-1 text-xs">
          <Trans>放置</Trans>
          <NativeSelect size="sm" value={placement} onChange={(event) => onPlacementChange(event.currentTarget.value as typeof placement)}>
            <option value="sequential"><Trans>连续放置</Trans></option>
            <option value="markers" disabled={sequenceMarkerCount === 0}><Trans>序列标记位置</Trans></option>
          </NativeSelect>
        </label>
        <label className="flex flex-col gap-1 text-xs">
          <Trans>方法</Trans>
          <NativeSelect size="sm" value={method} onChange={(event) => onMethodChange(event.currentTarget.value as typeof method)}>
            <option value="insert"><Trans>插入编辑</Trans></option>
            <option value="overwrite"><Trans>覆盖编辑</Trans></option>
          </NativeSelect>
        </label>
        <Checkbox
          size="sm"
          className="text-sm"
          checked={transitions}
          disabled={placement !== 'sequential'}
          onChange={onTransitionsChange}
        >
          <Trans>应用默认视频转场（重叠 0.5 秒）</Trans>
        </Checkbox>
        {placement !== 'markers' || sequenceMarkerCount >= selection.length ? null : (
          <p className="text-fail-text"><Trans>需要至少 {selection.length} 个序列标记；当前只有 {sequenceMarkerCount} 个。</Trans></p>
        )}
      </div>
    </Dialog>
  );
}

export function CreateMulticamDialog({
  open,
  automateAssets,
  selection,
  syncMethod,
  markerLabel,
  switchAudio,
  onSelectionChange,
  onSyncMethodChange,
  onMarkerLabelChange,
  onSwitchAudioChange,
  onConfirm,
  onClose,
}: {
  readonly open: boolean;
  readonly automateAssets: readonly MediaAsset[];
  readonly selection: readonly string[];
  readonly syncMethod: MulticamSyncMethod;
  readonly markerLabel: string;
  readonly switchAudio: boolean;
  readonly onSelectionChange: (updater: (current: readonly string[]) => readonly string[]) => void;
  readonly onSyncMethodChange: (value: MulticamSyncMethod) => void;
  readonly onMarkerLabelChange: (value: string) => void;
  readonly onSwitchAudioChange: (value: boolean) => void;
  readonly onConfirm: (request: CreateMulticamRequest) => void;
  readonly onClose: () => void;
}) {
  const multicamMissingAudio = syncMethod === 'audio'
    && selection.some((id) => automateAssets.find((asset) => asset.id === id)?.has_audio !== true);
  const multicamDisabledReason = selection.length < 2
    ? t`请至少选择 2 个摄像机角度`
    : syncMethod === 'marker' && markerLabel.trim() === ''
      ? t`请输入用于同步的标记名称`
      : multicamMissingAudio
        ? t`所选素材中包含无音轨视频，请改用时间码或标记同步`
        : undefined;

  return (
    <Dialog
      open={open}
      title={<Trans>创建多机位源序列</Trans>}
      confirmLabel={<Trans>同步并创建</Trans>}
      confirmDisabled={multicamDisabledReason !== undefined}
      confirmDisabledReason={multicamDisabledReason}
      onConfirm={() => {
        const selected = selection.flatMap((id) => automateAssets.find((asset) => asset.id === id) ?? []);
        onConfirm({
          assets: selected,
          syncMethod,
          markerLabel: syncMethod === 'marker' ? markerLabel.trim() : null,
          switchAudio,
        });
        onClose();
      }}
      onClose={onClose}
    >
      <div className="space-y-3 text-sm">
        <fieldset className="space-y-1.5">
          <legend className="text-xs font-semibold"><Trans>摄像机角度（2–9）</Trans></legend>
          {automateAssets.map((asset) => {
            const index = selection.indexOf(asset.id);
            return <div key={asset.id} className="flex items-center gap-2">
              <Checkbox
                size="sm"
                className="min-w-0 flex-1 text-sm"
                checked={index >= 0}
                disabled={index < 0 && selection.length >= 9}
                onChange={(checked) => onSelectionChange((current) => checked
                  ? [...current, asset.id]
                  : current.filter((id) => id !== asset.id))}
              >
                <span className="block truncate">{asset.name}</span>
              </Checkbox>
              {index < 0 ? null : <span className="font-mono text-xs tabular-nums text-neutral-500"><Trans>角度 {index + 1}</Trans></span>}
            </div>;
          })}
        </fieldset>
        <label className="flex flex-col gap-1 text-xs">
          <Trans>同步点</Trans>
          <NativeSelect size="sm" value={syncMethod} onChange={(event) => onSyncMethodChange(event.currentTarget.value as MulticamSyncMethod)}>
            <option value="timecode"><Trans>嵌入源时间码</Trans></option>
            <option value="audio"><Trans>音频波形</Trans></option>
            <option value="marker"><Trans>同名片段标记</Trans></option>
          </NativeSelect>
        </label>
        {syncMethod !== 'marker' ? null : (
          <label className="flex flex-col gap-1 text-xs">
            <Trans>标记名称</Trans>
            <Input size="sm" ground="bg" value={markerLabel} onChange={(event) => onMarkerLabelChange(event.currentTarget.value)} />
          </label>
        )}
        <Checkbox
          size="sm"
          className="text-sm"
          checked={switchAudio}
          onChange={onSwitchAudioChange}
        >
          <Trans>音频随摄像机切换；关闭时固定使用角度 1 音频</Trans>
        </Checkbox>
        {multicamMissingAudio ? (
          <p className="text-fail-text">
            <Trans>所选素材中包含无音轨的视频，无法按音频波形同步；请改用「嵌入源时间码」或「同名片段标记」。</Trans>
          </p>
        ) : null}
        <p className="text-warn-text"><Trans>创建后，同步好的多机位轨道会替换当前时间轴。整个操作可以一次撤销。</Trans></p>
      </div>
    </Dialog>
  );
}

export function DeleteMediaAssetDialog({
  open,
  busy,
  submitting,
  error,
  onConfirm,
  onClose,
}: {
  readonly open: boolean;
  readonly busy: boolean;
  readonly submitting: boolean;
  readonly error: string | null;
  readonly onConfirm: () => void;
  readonly onClose: () => void;
}) {
  return (
    <Dialog
      open={open}
      title={<Trans>从项目移除素材？</Trans>}
      confirmLabel={<Trans>移除素材</Trans>}
      tone="destructive"
      busy={submitting || busy}
      confirmDisabled={!open}
      onConfirm={onConfirm}
      onClose={onClose}
    >
      <div className="flex flex-col gap-3">
        <p><Trans>仅移除项目中的素材记录，保留源文件。</Trans></p>
        {error === null ? null : (
          <Alert
            variant="danger"
            action={{ label: <Trans>重试</Trans>, onAction: onConfirm, disabled: submitting || busy }}
          >
            {error}
          </Alert>
        )}
      </div>
    </Dialog>
  );
}
