import { t } from '@lingui/core/macro';

import type {
  AgentToolCall,
  AgentToolCallStarted,
  JsonValue,
} from '../../shared/desktop/dto';
import type { AgentCursorSummary } from '../editing/agentPanel/types';
import type {
  ProjectWorkspacePanelId,
  ProjectWorkspacePreset,
} from '../editing/projectWorkspaceLayout';

export type AgentWorkspaceUiCommand =
  | {
      readonly action: 'navigate';
      readonly route: string;
      readonly sessionId?: string | null | undefined;
    }
  | {
      readonly action: 'set_timeline_view';
      readonly projectId?: string | undefined;
      readonly playheadSeconds?: number | undefined;
      readonly rangeInSeconds?: number | null | undefined;
      readonly rangeOutSeconds?: number | null | undefined;
      readonly playing?: boolean | undefined;
      readonly selectedClipIds?: readonly string[] | undefined;
      readonly targetTrackIds?: readonly string[] | undefined;
    }
  | {
      readonly action: 'set_workspace_layout';
      readonly lens?: 'quick' | 'multitrack' | undefined;
      readonly showPanels?: readonly ProjectWorkspacePanelId[] | undefined;
      readonly hidePanels?: readonly ProjectWorkspacePanelId[] | undefined;
      readonly layoutPreset?: ProjectWorkspacePreset | undefined;
    }
  | {
      readonly action: 'focus_agent_cursor';
      readonly projectId?: string | null | undefined;
      readonly cursorLabel?: string | undefined;
      readonly cursorTrackId?: string | null | undefined;
      readonly cursorClipId?: string | null | undefined;
      readonly cursorTimeSeconds?: number | null | undefined;
    };

const AGENT_UI_EVENT = 'vibe-cs:agent-ui-command';

const VALID_PANELS: ReadonlySet<string> = new Set<ProjectWorkspacePanelId>([
  'project',
  'program',
  'source',
  'tactical',
  'timeline',
  'inspector',
  'agent',
  'mixer',
]);

const VALID_PRESETS: ReadonlySet<string> = new Set<ProjectWorkspacePreset>([
  'simple',
  'editing',
  'compare',
  'agent',
]);

export function dispatchAgentUiCommand(command: AgentWorkspaceUiCommand): void {
  if (typeof globalThis.dispatchEvent !== 'function' || typeof CustomEvent !== 'function') return;
  globalThis.dispatchEvent(new CustomEvent<AgentWorkspaceUiCommand>(AGENT_UI_EVENT, { detail: command }));
}

export function subscribeAgentUiCommands(
  listener: (command: AgentWorkspaceUiCommand) => void,
): () => void {
  if (typeof globalThis.addEventListener !== 'function') return () => undefined;
  const handler = (event: Event) => {
    const custom = event as CustomEvent<AgentWorkspaceUiCommand>;
    if (custom.detail !== undefined && custom.detail !== null) {
      listener(custom.detail);
    }
  };
  globalThis.addEventListener(AGENT_UI_EVENT, handler);
  return () => globalThis.removeEventListener(AGENT_UI_EVENT, handler);
}

function asObject(value: JsonValue | null | undefined): Record<string, JsonValue> | null {
  return value !== null && value !== undefined && typeof value === 'object' && !Array.isArray(value)
    ? value
    : null;
}

function asStringArray(value: JsonValue | undefined): string[] | undefined {
  if (!Array.isArray(value)) return undefined;
  return value.filter((item): item is string => typeof item === 'string');
}

export function withSessionQuery(route: string, sessionId: string | null): string {
  if (sessionId === null || !/^\/projects\/[^/?#]+/u.test(route)) return route;
  const [pathAndQuery = route, hash] = route.split('#', 2);
  const [pathname = pathAndQuery, query = ''] = pathAndQuery.split('?', 2);
  const params = new URLSearchParams(query);
  if (!params.has('session')) {
    params.set('session', sessionId);
  }
  const search = params.toString();
  return `${pathname}${search === '' ? '' : `?${search}`}${hash === undefined ? '' : `#${hash}`}`;
}

export function extractTouchedProjectId(call: AgentToolCall): string | null {
  if (call.status !== 'completed') return null;
  const input = asObject(call.input);
  const output = asObject(call.output);
  if (call.name === 'manage_projects') {
    if (input?.action === 'create_project' && typeof output?.id === 'string') {
      return output.id;
    }
    const project = asObject(output?.project);
    if (typeof project?.id === 'string') return project.id;
  }
  if (
    call.name === 'edit_project'
    || call.name === 'replace_story_timeline'
  ) {
    const project = asObject(output?.project);
    if (typeof project?.id === 'string') return project.id;
    if (typeof input?.projectId === 'string') return input.projectId;
  }
  return null;
}

export function extractUiCommandFromToolCall(
  call: AgentToolCall,
  sessionId: string | null,
): AgentWorkspaceUiCommand | null {
  if (call.status !== 'completed' || call.name !== 'control_workspace_ui') return null;
  const output = asObject(call.output);
  const payload = asObject(output?.uiCommand) ?? asObject(call.input);
  if (payload === null) return null;
  const action = payload.action;
  if (action === 'navigate' && typeof payload.route === 'string' && payload.route.startsWith('/')) {
    return {
      action: 'navigate',
      route: withSessionQuery(payload.route, sessionId),
      sessionId,
    };
  }
  if (action === 'set_timeline_view') {
    const selectedClipIds = asStringArray(payload.selectedClipIds);
    const targetTrackIds = asStringArray(payload.targetTrackIds);
    return {
      action: 'set_timeline_view',
      ...(typeof payload.projectId === 'string' ? { projectId: payload.projectId } : {}),
      ...(typeof payload.playheadSeconds === 'number' && Number.isFinite(payload.playheadSeconds)
        ? { playheadSeconds: Math.max(0, payload.playheadSeconds) }
        : {}),
      ...(payload.rangeInSeconds === null || (typeof payload.rangeInSeconds === 'number' && Number.isFinite(payload.rangeInSeconds))
        ? { rangeInSeconds: payload.rangeInSeconds }
        : {}),
      ...(payload.rangeOutSeconds === null || (typeof payload.rangeOutSeconds === 'number' && Number.isFinite(payload.rangeOutSeconds))
        ? { rangeOutSeconds: payload.rangeOutSeconds }
        : {}),
      ...(typeof payload.playing === 'boolean' ? { playing: payload.playing } : {}),
      ...(selectedClipIds === undefined ? {} : { selectedClipIds }),
      ...(targetTrackIds === undefined ? {} : { targetTrackIds }),
    };
  }
  if (action === 'set_workspace_layout') {
    const lens = payload.lens === 'quick' || payload.lens === 'multitrack' ? payload.lens : undefined;
    const rawShow = asStringArray(payload.showPanels)?.filter((id): id is ProjectWorkspacePanelId => VALID_PANELS.has(id));
    const rawHide = asStringArray(payload.hidePanels)?.filter((id): id is ProjectWorkspacePanelId => VALID_PANELS.has(id));
    const preset = typeof payload.layoutPreset === 'string' && VALID_PRESETS.has(payload.layoutPreset)
      ? (payload.layoutPreset as ProjectWorkspacePreset)
      : undefined;
    return {
      action: 'set_workspace_layout',
      ...(lens === undefined ? {} : { lens }),
      ...(rawShow === undefined ? {} : { showPanels: rawShow }),
      ...(rawHide === undefined ? {} : { hidePanels: rawHide }),
      ...(preset === undefined ? {} : { layoutPreset: preset }),
    };
  }
  if (action === 'focus_agent_cursor') {
    return {
      action: 'focus_agent_cursor',
      projectId: typeof payload.projectId === 'string' ? payload.projectId : null,
      ...(typeof payload.cursorLabel === 'string' ? { cursorLabel: payload.cursorLabel } : {}),
      cursorTrackId: typeof payload.cursorTrackId === 'string' ? payload.cursorTrackId : null,
      cursorClipId: typeof payload.cursorClipId === 'string' ? payload.cursorClipId : null,
      cursorTimeSeconds: typeof payload.cursorTimeSeconds === 'number' && Number.isFinite(payload.cursorTimeSeconds)
        ? Math.max(0, payload.cursorTimeSeconds)
        : null,
    };
  }
  return null;
}

export function deriveAgentCursorFromToolCall(
  fallbackProjectId: string | null,
  call: AgentToolCallStarted | AgentToolCall,
): AgentCursorSummary | null {
  const input = asObject(call.input);
  if (input === null) return null;
  const projectId = typeof input.projectId === 'string' ? input.projectId : fallbackProjectId;

  if (call.name === 'control_workspace_ui') {
    if (input.action === 'focus_agent_cursor') {
      return {
        projectId,
        trackId: typeof input.cursorTrackId === 'string' ? input.cursorTrackId : null,
        clipId: typeof input.cursorClipId === 'string' ? input.cursorClipId : null,
        timeSeconds: typeof input.cursorTimeSeconds === 'number' && Number.isFinite(input.cursorTimeSeconds)
          ? Math.max(0, input.cursorTimeSeconds)
          : null,
        label: typeof input.cursorLabel === 'string' && input.cursorLabel.trim() !== ''
          ? input.cursorLabel
          : t`Agent 正在定位时间线位置`,
      };
    }
    if (input.action === 'set_timeline_view') {
      const clipIds = asStringArray(input.selectedClipIds);
      const trackIds = asStringArray(input.targetTrackIds);
      const playhead = typeof input.playheadSeconds === 'number' && Number.isFinite(input.playheadSeconds)
        ? Math.max(0, input.playheadSeconds)
        : null;
      return {
        projectId,
        trackId: trackIds?.[0] ?? null,
        clipId: clipIds?.[0] ?? null,
        timeSeconds: playhead,
        label: t`Agent 正在同步时间线视图`,
      };
    }
  }

  if (call.name === 'edit_project') {
    const summary = typeof input.summary === 'string' && input.summary.trim() !== ''
      ? input.summary
      : t`Agent 正在更新时间线`;
    if (Array.isArray(input.operations)) {
      let clipId: string | null = null;
      let trackId: string | null = null;
      let timeSeconds: number | null = null;
      for (const rawOp of input.operations) {
        const op = asObject(rawOp);
        if (op === null) continue;
        if (clipId === null && typeof op.clip_id === 'string') clipId = op.clip_id;
        if (trackId === null && typeof op.track_id === 'string') trackId = op.track_id;
        const clip = asObject(op.clip);
        if (clipId === null && typeof clip?.id === 'string') clipId = clip.id;
        const placement = asObject(clip?.placement);
        if (timeSeconds === null && typeof placement?.start === 'number' && Number.isFinite(placement.start)) {
          timeSeconds = Math.max(0, placement.start);
        }
      }
      return {
        projectId,
        trackId,
        clipId,
        timeSeconds,
        label: summary,
      };
    }
    const clipId = typeof input.clipId === 'string'
      ? input.clipId
      : asStringArray(input.clipIds)?.[0] ?? null;
    const timeSeconds = typeof input.startSeconds === 'number' && Number.isFinite(input.startSeconds)
      ? Math.max(0, input.startSeconds)
      : typeof input.splitTimeSeconds === 'number' && Number.isFinite(input.splitTimeSeconds)
        ? Math.max(0, input.splitTimeSeconds)
        : null;
    return {
      projectId,
      trackId: typeof input.trackId === 'string' ? input.trackId : null,
      clipId,
      timeSeconds,
      label: summary,
    };
  }

  if (call.name === 'replace_story_timeline') {
    const summary = typeof input.summary === 'string' && input.summary.trim() !== ''
      ? input.summary
      : t`Agent 正在重排主轨道`;
    return {
      projectId,
      trackId: null,
      clipId: null,
      timeSeconds: 0,
      label: summary,
    };
  }

  return null;
}
