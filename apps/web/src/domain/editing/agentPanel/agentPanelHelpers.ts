import { t } from '@lingui/core/macro';

import type { AgentSessionEntry, AgentToolCall, JsonValue, OutputKind } from '../../../shared/desktop/dto';
import type {
  ExternalActionKind,
  ExternalExecutionConfirmation,
  ProjectAgentToolActivity,
} from './types';

const EXTERNAL_ACTION_KINDS: ReadonlySet<string> = new Set<ExternalActionKind>([
  'delete_project',
  'delete_demo',
  'delete_output',
  'delete_media_asset',
  'launch_cs2_playback',
  'stop_cs2_playback',
  'rewrite_demo_cosmetics',
]);

export function pendingConfirmationToolCall(entries: readonly AgentSessionEntry[]): string | null {
  const decided = new Set(entries.flatMap((entry) => entry.kind === 'tool_decision' ? [entry.tool_call_id] : []));
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index]!;
    if (entry.kind !== 'assistant') continue;
    const call = entry.tool_calls.toReversed().find((candidate) =>
      confirmationOf(candidate) !== null && !decided.has(candidate.id));
    if (call !== undefined) return call.id;
  }
  return null;
}

export function confirmationOf(call: AgentToolCall | ProjectAgentToolActivity): ExternalExecutionConfirmation | null {
  if (call.status !== 'awaiting_confirmation' || call.output === null) return null;
  const output = jsonObject(call.output);
  if (output?.status !== 'requires_human_confirmation') return null;
  const action = output.action;
  const input = jsonObject(call.input);
  if (action === 'recording' || action === 'export') {
    const projectId = output.projectId;
    const baseRevision = output.baseRevision;
    if (typeof projectId !== 'string' || !Number.isSafeInteger(baseRevision) || Number(baseRevision) < 1) return null;
    const rawIds = input?.clipIds;
    const clipIds = Array.isArray(rawIds) ? rawIds.filter((value): value is string => typeof value === 'string') : [];
    const summary = typeof input?.summary === 'string' ? input.summary : undefined;
    const encoder = typeof input?.encoder === 'string' ? input.encoder : undefined;
    const quality = typeof input?.quality === 'number' && Number.isFinite(input.quality) ? input.quality : undefined;
    const rangeStartSeconds = typeof input?.rangeStartSeconds === 'number' && Number.isFinite(input.rangeStartSeconds)
      ? input.rangeStartSeconds
      : undefined;
    const rangeEndSeconds = typeof input?.rangeEndSeconds === 'number' && Number.isFinite(input.rangeEndSeconds)
      ? input.rangeEndSeconds
      : undefined;
    const recordAndExport = typeof input?.recordAndExport === 'boolean' ? input.recordAndExport : undefined;
    return {
      action,
      projectId,
      baseRevision: Number(baseRevision),
      clipIds,
      ...(summary === undefined ? {} : { summary }),
      ...(encoder === undefined ? {} : { encoder }),
      ...(quality === undefined ? {} : { quality }),
      ...(rangeStartSeconds === undefined ? {} : { rangeStartSeconds }),
      ...(rangeEndSeconds === undefined ? {} : { rangeEndSeconds }),
      ...(recordAndExport === undefined ? {} : { recordAndExport }),
    };
  }
  if (typeof action === 'string' && EXTERNAL_ACTION_KINDS.has(action)) {
    const summary = typeof output.summary === 'string'
      ? output.summary
      : typeof input?.summary === 'string'
        ? input.summary
        : '';
    if (summary.trim() === '') return null;
    const projectId = typeof output.projectId === 'string'
      ? output.projectId
      : typeof input?.projectId === 'string'
        ? input.projectId
        : null;
    const rawRev = output.baseRevision ?? input?.baseRevision;
    const baseRevision = typeof rawRev === 'number' && Number.isSafeInteger(rawRev) ? rawRev : null;
    const demoId = typeof input?.demoId === 'string' ? input.demoId : undefined;
    const assetId = typeof input?.assetId === 'string' ? input.assetId : undefined;
    const outputKind: OutputKind | undefined = input?.outputKind === 'recording' || input?.outputKind === 'export'
      ? input.outputKind
      : undefined;
    const outputId = typeof input?.outputId === 'string' ? input.outputId : undefined;
    const round = typeof input?.round === 'number' && Number.isSafeInteger(input.round) ? input.round : undefined;
    const startTick = typeof input?.startTick === 'number' && Number.isSafeInteger(input.startTick) ? input.startTick : undefined;
    const playerId = typeof input?.playerId === 'string' ? input.playerId : undefined;
    const cosmeticPlanId = typeof input?.cosmeticPlanId === 'string' ? input.cosmeticPlanId : undefined;
    return {
      action: action as ExternalActionKind,
      summary,
      projectId,
      baseRevision,
      ...(demoId === undefined ? {} : { demoId }),
      ...(assetId === undefined ? {} : { assetId }),
      ...(outputKind === undefined ? {} : { outputKind }),
      ...(outputId === undefined ? {} : { outputId }),
      ...(round === undefined ? {} : { round }),
      ...(startTick === undefined ? {} : { startTick }),
      ...(playerId === undefined ? {} : { playerId }),
      ...(cosmeticPlanId === undefined ? {} : { cosmeticPlanId }),
    };
  }
  return null;
}

function jsonObject(value: JsonValue): Record<string, JsonValue> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value : null;
}

export function toolLabel(call: AgentToolCall | ProjectAgentToolActivity): string {
  const input = jsonObject(call.input);
  switch (call.name) {
    case 'read_workspace': {
      const detail = input?.detail;
      return detail === 'assets' ? t`读取素材库`
        : detail === 'recorded_clips' ? t`读取已录制片段`
        : detail === 'change_history' ? t`读取修改历史`
        : detail === 'app_overview' ? t`读取工作台概览`
        : detail === 'coverage' ? t`检查镜头范围`
        : detail === 'delivery' ? t`检查交付状态`
        : detail === 'editing_reference' ? t`读取编辑参考`
        : detail === 'timeline' ? t`读取时间线详情` : t`读取作品摘要`;
    }
    case 'manage_demos': {
      const action = input?.action;
      return typeof action === 'string' && action.includes('analysis')
        ? t`管理比赛分析`
        : typeof action === 'string' && action.includes('cosmetic')
          ? t`检查与准备皮肤计划`
          : action === 'generate_tactical_review'
            ? t`生成战术复盘`
            : t`查询 Demo 资料库`;
    }
    case 'read_demo_evidence': {
      const section = input?.section;
      return section === 'cinematic_scenes' || section === 'round_spatial' || section === 'clip_camera_preview'
        ? t`读取空间与机位上下文`
        : t`分析比赛证据`;
    }
    case 'manage_players_and_reviews': {
      const action = input?.action;
      return typeof action === 'string' && (action.includes('tag') || action.includes('metadata'))
        ? t`整理复盘标签与备注`
        : t`查询选手与阵容数据`;
    }
    case 'manage_projects': return t`管理作品`;
    case 'manage_media': return t`处理媒体与音频节拍`;
    case 'edit_project': return input?.action !== undefined ? t`精修时间线片段` : t`修改时间线`;
    case 'replace_story_timeline': return t`重排主轨道剪辑单`;
    case 'control_workspace_ui': return t`定位与切换界面视图`;
    case 'request_confirmation': {
      const action = input?.action ?? jsonObject(call.output)?.action;
      return action === 'recording'
        ? t`请求录制片段`
        : action === 'export'
          ? t`请求导出`
          : t`请求执行外部操作`;
    }
    default: return call.name;
  }
}

export function toolSummary(call: AgentToolCall | ProjectAgentToolActivity): string {
  const confirmation = confirmationOf(call);
  if (confirmation?.action === 'recording') return t`还没有开始录制，等你确认。`;
  if (confirmation?.action === 'export') {
    return confirmation.recordAndExport === true
      ? t`还没有开始录制与导出，等你确认。`
      : t`还没有开始导出，等你确认。`;
  }
  if (confirmation !== null) return t`该操作需要你确认后才会执行。`;
  if (call.status === 'failed') {
    return t`这一步未完成，展开详情查看原因。`;
  }
  const input = jsonObject(call.input);
  if (call.status === 'running') {
    switch (call.name) {
      case 'read_workspace': {
        const detail = input?.detail;
        return detail === 'assets' ? t`正在查找作品中导入的素材…`
          : detail === 'coverage' ? t`正在检查录制范围…`
          : detail === 'delivery' ? t`正在检查交付状态…`
          : detail === 'editing_reference' ? t`正在准备编辑…`
          : detail === 'timeline' ? t`正在查看时间线…` : t`正在查看作品…`;
      }
      case 'manage_demos': return t`正在处理 Demo 资料库或分析任务…`;
      case 'read_demo_evidence': return t`正在查看比赛证据与空间坐标…`;
      case 'manage_players_and_reviews': return t`正在处理选手统计或复盘备注…`;
      case 'manage_projects': return t`正在处理作品操作…`;
      case 'manage_media': return t`正在处理媒体素材或音乐节拍…`;
      case 'edit_project': return t`正在更新时间线…`;
      case 'replace_story_timeline': return t`正在重排主轨道…`;
      case 'control_workspace_ui': return t`正在同步工作区视图…`;
      default: return t`正在处理…`;
    }
  }
  switch (call.name) {
    case 'read_workspace': {
      const detail = input?.detail;
      return detail === 'assets' ? t`已查看作品素材。`
        : detail === 'coverage' ? t`已检查录制范围，请在录制后确认画面。`
        : detail === 'delivery' ? t`已读取素材完整性和成品文件信息。`
        : detail === 'editing_reference' ? t`已准备好编辑。`
        : detail === 'timeline' ? t`已查看时间线。` : t`已查看作品和素材。`;
    }
    case 'manage_demos': return t`已完成 Demo 资料库或分析操作。`;
    case 'read_demo_evidence': return t`已查看比赛事件与机位证据。`;
    case 'manage_players_and_reviews': return t`已完成选手与复盘备注操作。`;
    case 'manage_projects': return t`已完成作品操作。`;
    case 'manage_media': return t`已完成媒体与音频处理。`;
    case 'edit_project': return t`修改已写入时间线。`;
    case 'replace_story_timeline': return t`主轨道已替换。`;
    case 'control_workspace_ui': return t`已同步界面视图。`;
    default: return t`已完成。`;
  }
}

export function conversationTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}
