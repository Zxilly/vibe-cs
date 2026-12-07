import { t } from '@lingui/core/macro';

import type { AgentSessionEntry, AgentToolCall, JsonValue } from '../../../shared/desktop/dto';
import type { ExternalExecutionConfirmation, ProjectAgentToolActivity } from './types';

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
  if (action !== 'recording' && action !== 'export') return null;
  const projectId = output.projectId;
  const baseRevision = output.baseRevision;
  if (typeof projectId !== 'string' || !Number.isSafeInteger(baseRevision) || Number(baseRevision) < 1) return null;
  const input = jsonObject(call.input);
  const rawIds = input?.clipIds;
  const clipIds = Array.isArray(rawIds) ? rawIds.filter((value): value is string => typeof value === 'string') : [];
  return { action, projectId, baseRevision: Number(baseRevision), clipIds };
}

function jsonObject(value: JsonValue): Record<string, JsonValue> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value : null;
}

export function toolLabel(call: AgentToolCall | ProjectAgentToolActivity): string {
  switch (call.name) {
    case 'read_workspace': {
      const detail = jsonObject(call.input)?.detail;
      return detail === 'assets' ? t`读取素材库`
        : detail === 'coverage' ? t`检查镜头范围`
        : detail === 'editing_reference' ? t`读取编辑参考`
        : detail === 'timeline' ? t`读取时间线详情` : t`读取作品摘要`;
    }
    case 'read_demo_evidence': return t`分析 Demo`;
    case 'read_cinematic_context': return t`读取镜头上下文`;
    case 'read_project_delivery': return t`检查交付状态`;
    case 'apply_project_patch': return t`修改时间线`;
    case 'replace_story_timeline': return t`重排时间线`;
    case 'request_project_recording': return t`请求录制片段`;
    case 'request_project_export': return t`请求导出`;
    default: return call.name;
  }
}

export function toolSummary(call: AgentToolCall | ProjectAgentToolActivity): string {
  const confirmation = confirmationOf(call);
  if (confirmation?.action === 'recording') return t`还没有开始录制，等你确认。`;
  if (confirmation?.action === 'export') return t`还没有开始导出，等你确认。`;
  if (call.status === 'failed') {
    return t`这一步未完成，展开详情查看原因。`;
  }
  if (call.status === 'running') {
    switch (call.name) {
      case 'read_workspace': {
        const detail = jsonObject(call.input)?.detail;
        return detail === 'assets' ? t`正在查找作品中导入的素材…`
          : detail === 'coverage' ? t`正在检查录制范围…`
          : detail === 'editing_reference' ? t`正在准备编辑…`
          : detail === 'timeline' ? t`正在查看时间线…` : t`正在查看作品…`;
      }
      case 'read_demo_evidence': return t`正在查看比赛事件…`;
      case 'read_cinematic_context': return t`正在读取镜头路径与战术上下文…`;
      case 'read_project_delivery': return t`检查交付状态`;
      case 'apply_project_patch': return t`正在更新作品…`;
      case 'replace_story_timeline': return t`正在检查主轨道…`;
      default: return t`正在处理…`;
    }
  }
  switch (call.name) {
    case 'read_workspace': {
      const detail = jsonObject(call.input)?.detail;
      return detail === 'assets' ? t`已查看作品素材。`
        : detail === 'coverage' ? t`已检查录制范围，请在录制后确认画面。`
        : detail === 'editing_reference' ? t`已准备好编辑。`
        : detail === 'timeline' ? t`已查看时间线。` : t`已查看作品和素材。`;
    }
    case 'read_demo_evidence': return t`已查看比赛事件。`;
    case 'read_cinematic_context': return t`已读取镜头路径与战术上下文。`;
    case 'read_project_delivery': return t`已读取素材完整性和导出文件信息。`;
    case 'apply_project_patch': return t`修改已写入时间线。`;
    case 'replace_story_timeline': return t`主轨道已替换。`;
    default: return t`已完成。`;
  }
}

export function conversationTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}
