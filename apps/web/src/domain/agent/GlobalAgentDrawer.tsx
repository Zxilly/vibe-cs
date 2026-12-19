import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  ArrowRight,
  CircleAlert,
  MessageSquarePlus,
  Send,
  Sparkles,
  Square,
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useAgentStatus } from '../../data/config';
import { useNativeShell } from '../../data/nativeShell';
import {
  useExportProject,
  useProjectDeliveryGate,
  useStartProjectRecording,
} from '../../data/projects';
import {
  useAgentChatStream,
  useAgentSession,
  useAgentSessionList,
  useAppendAgentSessionEntry,
  useCreateAgentSession,
} from '../../data/sessions';
import { Empty } from '../../design/data';
import { Drawer, toast } from '../../design/feedback';
import { Badge, Button, NativeSelect, Textarea } from '../../design/primitives';
import type { AgentSessionEntry } from '../../shared/desktop/dto';
import {
  AgentMarkdown,
  ConversationEntry,
  ConversationError,
  ConversationShell,
} from '../editing/agentPanel/AgentConversationParts';
import { pendingConfirmationToolCall } from '../editing/agentPanel/agentPanelHelpers';
import { ToolCallCard } from '../editing/agentPanel/ToolCallCard';
import type {
  AppExternalExecutionConfirmation,
  ProjectExecutionConfirmation,
  ToolDecisionEntry,
} from '../editing/agentPanel/types';
import { useAgentStore } from './agentStore';
import {
  deriveAgentCursorFromToolCall,
  dispatchAgentUiCommand,
  extractTouchedProjectId,
  extractUiCommandFromToolCall,
  withSessionQuery,
} from './agentUiBridge';
import { useExternalConfirmationExecutor } from './useExternalConfirmationExecutor';

const EMPTY_ENTRIES: readonly AgentSessionEntry[] = [];

export interface GlobalAgentDrawerProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly pathname: string;
  readonly search: string;
  readonly onNavigate: (to: string) => void;
}

interface RouteAgentContext {
  readonly label: string;
  readonly activeDemoId?: string | undefined;
  readonly activePlayerId?: string | undefined;
  readonly activeProjectId: string | null;
  readonly prompts: readonly string[];
}

function deriveRouteContext(pathname: string): RouteAgentContext {
  const matchDemo = /^\/match\/([^/]+)/u.exec(pathname);
  if (matchDemo?.[1] !== undefined) {
    return {
      label: t`当前比赛复盘`,
      activeDemoId: decodeURIComponent(matchDemo[1]),
      activeProjectId: null,
      prompts: [
        t`总结这场比赛的关键胜负手与经济转折`,
        t`挑出这场比赛最精彩的 4 个高光创建新作品`,
        t`分析这场比赛双方的道具效率与首杀对位`,
      ],
    };
  }
  const matchPlayer = /^\/players\/([^/]+)/u.exec(pathname);
  if (matchPlayer?.[1] !== undefined) {
    return {
      label: t`当前选手分析`,
      activePlayerId: decodeURIComponent(matchPlayer[1]),
      activeProjectId: null,
      prompts: [
        t`总结这位选手的强项地图与数据表现`,
        t`挑出这位选手的高光片段创建集锦作品`,
        t`给这位选手添加复盘备注`,
      ],
    };
  }
  if (pathname.startsWith('/library')) {
    return {
      label: t`Demo 资料库`,
      activeProjectId: null,
      prompts: [
        t`检查未分析的 Demo 并开始解析`,
        t`挑最近一场已分析比赛创建高光作品`,
        t`按地图统计资料库中的比赛胜负分布`,
      ],
    };
  }
  if (pathname.startsWith('/players')) {
    return {
      label: t`选手与阵容`,
      activeProjectId: null,
      prompts: [
        t`列出综合表现最好的前五名选手`,
        t`对比排名前两位选手的数据差异`,
        t`挑出击杀王的高光时刻创建新作品`,
      ],
    };
  }
  return {
    label: t`全局工作台`,
    activeProjectId: null,
    prompts: [
      t`挑最近一场比赛自动剪成高光作品`,
      t`总结最近比赛的关键回合与战术得失`,
      t`检查未分析的 Demo 并开始解析`,
    ],
  };
}

export function GlobalAgentDrawer({
  open,
  onClose,
  pathname,
  search,
  onNavigate,
}: GlobalAgentDrawerProps) {
  const nativeShell = useNativeShell();
  const agentStatus = useAgentStatus({ enabled: open });
  const agentReady = agentStatus.data?.configured === true;
  const globalSessionId = useAgentStore((state) => state.globalSessionId);
  const setGlobalSessionId = useAgentStore((state) => state.setGlobalSessionId);
  const pendingPrompt = useAgentStore((state) => state.pendingPrompt);
  const consumePendingPrompt = useAgentStore((state) => state.consumePendingPrompt);
  const setAgentCursor = useAgentStore((state) => state.setAgentCursor);

  const sessionsQuery = useAgentSessionList({ limit: 30 }, { enabled: open });
  const sessions = sessionsQuery.data?.items ?? [];
  const effectiveSessionId = globalSessionId ?? sessions[0]?.id ?? null;
  const sessionQuery = useAgentSession(open ? effectiveSessionId : null);
  const session = sessionQuery.data ?? null;

  const createSession = useCreateAgentSession();
  const appendEntry = useAppendAgentSessionEntry();
  const startRecording = useStartProjectRecording();
  const exportProject = useExportProject();
  const externalExecutor = useExternalConfirmationExecutor();

  const [draftMessage, setDraftMessage] = useState('');
  const [submissionError, setSubmissionError] = useState<string | null>(null);
  const [touchedProjectId, setTouchedProjectId] = useState<string | null>(null);
  const deferredNavigateRef = useRef<string | null>(null);
  const activeTurnSessionRef = useRef<string | null>(effectiveSessionId);
  useEffect(() => {
    activeTurnSessionRef.current = effectiveSessionId;
  }, [effectiveSessionId]);

  const deliveryGate = useProjectDeliveryGate(open ? touchedProjectId : null);
  const conversationEndRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  const routeContext = useMemo(() => deriveRouteContext(pathname), [pathname]);

  const chat = useAgentChatStream({
    sessionId: effectiveSessionId,
    onToolCallStarted: (call) => {
      const cursor = deriveAgentCursorFromToolCall(touchedProjectId, call);
      if (cursor !== null) setAgentCursor(cursor);
    },
    onToolCallFinished: (call) => {
      const projectFromCall = extractTouchedProjectId(call);
      if (projectFromCall !== null) {
        setTouchedProjectId(projectFromCall);
      }
      const cursor = deriveAgentCursorFromToolCall(projectFromCall ?? touchedProjectId, call);
      if (cursor !== null) setAgentCursor(cursor);
      const command = extractUiCommandFromToolCall(call, activeTurnSessionRef.current);
      if (command !== null) {
        if (command.action === 'navigate') {
          deferredNavigateRef.current = command.route;
        } else {
          dispatchAgentUiCommand(command);
        }
      }
    },
  });

  const ensureSessionId = useCallback(async (seedTitle: string): Promise<string> => {
    if (effectiveSessionId !== null) {
      if (globalSessionId !== effectiveSessionId) setGlobalSessionId(effectiveSessionId);
      return effectiveSessionId;
    }
    const title = seedTitle.trim().slice(0, 36) || t`Agent 对话`;
    const created = await createSession.mutateAsync(title);
    setGlobalSessionId(created.id);
    activeTurnSessionRef.current = created.id;
    return created.id;
  }, [createSession, effectiveSessionId, globalSessionId, setGlobalSessionId]);

  const sendPrompt = useCallback(async (rawText: string) => {
    const next = rawText.trim();
    if (next === '' || chat.streaming || createSession.isPending || !agentReady) return;
    setSubmissionError(null);
    deferredNavigateRef.current = null;
    const sessionId = await ensureSessionId(next);
    const currentRoute = `${pathname}${search}`;
    await chat.send({
      message: next,
      sessionId,
      projectId: touchedProjectId ?? routeContext.activeProjectId,
      workspaceContext: {
        projectId: touchedProjectId ?? routeContext.activeProjectId,
        lens: 'quick',
        currentRoute,
        ...(routeContext.activeDemoId === undefined ? {} : { activeDemoId: routeContext.activeDemoId }),
        ...(routeContext.activePlayerId === undefined ? {} : { activePlayerId: routeContext.activePlayerId }),
      },
    });
    const targetRoute = deferredNavigateRef.current;
    deferredNavigateRef.current = null;
    if (targetRoute !== null) {
      const resolved = withSessionQuery(targetRoute, sessionId);
      if (/^\/projects\/[^/?#]+/u.test(resolved)) {
        onClose();
      }
      onNavigate(resolved);
    }
  }, [
    agentReady,
    chat,
    createSession.isPending,
    ensureSessionId,
    onClose,
    onNavigate,
    pathname,
    routeContext,
    search,
    touchedProjectId,
  ]);

  useEffect(() => {
    if (!open || pendingPrompt === null || !agentReady || chat.streaming || createSession.isPending) {
      return;
    }
    const prompt = consumePendingPrompt();
    if (prompt === null) return;
    queueMicrotask(() => {
      void sendPrompt(prompt).catch((cause: unknown) => {
        const detail = cause instanceof Error ? cause.message : String(cause);
        setSubmissionError(t`未能发送指令，请重试。${detail}`);
      });
    });
  }, [agentReady, chat.streaming, consumePendingPrompt, createSession.isPending, open, pendingPrompt, sendPrompt]);

  const entries = session?.entries ?? EMPTY_ENTRIES;
  const conversationEmpty =
    entries.length === 0
    && chat.draft === ''
    && (chat.activity === undefined || chat.activity.length === 0);

  useEffect(() => {
    if (!open || conversationEmpty) return;
    conversationEndRef.current?.scrollIntoView({ block: 'end' });
  }, [chat.activity?.length, chat.draft, conversationEmpty, entries.length, open, session?.id]);

  const pendingConfirmationId = pendingConfirmationToolCall(entries);
  const toolDecisions = useMemo(() => {
    const map = new Map<string, ToolDecisionEntry>();
    for (const entry of entries) {
      if (entry.kind === 'tool_decision') map.set(entry.tool_call_id, entry);
    }
    return map;
  }, [entries]);

  const confirming =
    appendEntry.isPending
    || startRecording.isPending
    || exportProject.isPending
    || externalExecutor.pending;

  const recordDecision = async (
    toolCallId: string,
    decision: 'approved' | 'rejected',
    content: string,
  ) => {
    if (effectiveSessionId === null) return;
    await appendEntry.mutateAsync({
      sessionId: effectiveSessionId,
      draft: {
        kind: 'tool_decision',
        tool_call_id: toolCallId,
        decision,
        content,
      },
    });
  };

  const handleConfirmRecording = async (
    toolCallId: string,
    confirmation: ProjectExecutionConfirmation,
  ) => {
    await startRecording.mutateAsync({
      projectId: confirmation.projectId,
      expectedRevision: confirmation.baseRevision,
      clipIds: confirmation.clipIds,
    });
    await recordDecision(toolCallId, 'approved', t`已确认并开始录制缺失片段。`);
    toast.success(t`已开始后台录制`);
  };

  const handleConfirmExport = async (
    toolCallId: string,
    confirmation: ProjectExecutionConfirmation,
  ) => {
    const gateReady = deliveryGate.data?.ready === true;
    if (confirmation.recordAndExport === true && !gateReady) {
      await startRecording.mutateAsync({
        projectId: confirmation.projectId,
        expectedRevision: confirmation.baseRevision,
        clipIds: confirmation.clipIds,
        autoExport: {
          encoder: confirmation.encoder ?? 'auto',
          quality: confirmation.quality ?? 80,
          ...(confirmation.rangeStartSeconds === undefined ? {} : { rangeStartSeconds: confirmation.rangeStartSeconds }),
          ...(confirmation.rangeEndSeconds === undefined ? {} : { rangeEndSeconds: confirmation.rangeEndSeconds }),
        },
      });
      await recordDecision(toolCallId, 'approved', t`已确认启动自动录制并导出流程。`);
      toast.success(t`已开始录制，完成后将自动导出 MP4`);
      return;
    }
    await exportProject.mutateAsync({
      projectId: confirmation.projectId,
      expectedRevision: confirmation.baseRevision,
      ...(confirmation.encoder === undefined ? {} : { encoder: confirmation.encoder }),
      ...(confirmation.quality === undefined ? {} : { quality: confirmation.quality }),
      ...(confirmation.rangeStartSeconds === undefined ? {} : { rangeStartSeconds: confirmation.rangeStartSeconds }),
      ...(confirmation.rangeEndSeconds === undefined ? {} : { rangeEndSeconds: confirmation.rangeEndSeconds }),
    });
    await recordDecision(toolCallId, 'approved', t`已确认并开始导出 MP4。`);
    toast.success(t`已开始后台导出`);
  };

  const handleConfirmExternal = async (
    toolCallId: string,
    confirmation: AppExternalExecutionConfirmation,
  ) => {
    const summary = await externalExecutor.execute(confirmation);
    await recordDecision(toolCallId, 'approved', summary);
  };

  const handleRejectConfirmation = async (toolCallId: string) => {
    await recordDecision(toolCallId, 'rejected', t`已拒绝这次执行请求。`);
  };

  const handleStartNewSession = async () => {
    if (chat.streaming || createSession.isPending) return;
    try {
      const created = await createSession.mutateAsync(t`Agent 对话`);
      setGlobalSessionId(created.id);
      setTouchedProjectId(null);
      setSubmissionError(null);
      inputRef.current?.focus();
    } catch (cause) {
      const detail = cause instanceof Error ? cause.message : String(cause);
      toast.error(t`无法新建对话`, { description: detail });
    }
  };

  const submitDraft = () => {
    const next = draftMessage.trim();
    if (next === '' || chat.streaming || createSession.isPending || !agentReady) return;
    setDraftMessage('');
    void sendPrompt(next).catch((cause: unknown) => {
      setDraftMessage(next);
      const detail = cause instanceof Error ? cause.message : String(cause);
      setSubmissionError(t`未能保存这次对话，请重试。${detail}`);
    });
  };

  const composerDisabledReason = !agentReady
    ? t`先配置 Agent 模型`
    : chat.streaming
      ? t`Agent 正在回复`
      : createSession.isPending
        ? t`正在创建对话`
        : undefined;

  return (
    <Drawer
      open={open}
      onClose={onClose}
      width="wide"
      title={
        <span className="inline-flex items-center gap-1.5">
          <Sparkles className="size-4 text-accent-600" aria-hidden="true" />
          <Trans>Agent 助手</Trans>
        </span>
      }
      description={<Badge size="sm">{routeContext.label}</Badge>}
      bodyClassName="flex min-h-0 flex-col overflow-hidden p-0"
    >
      <div
        data-global-agent-drawer
        className="flex min-h-0 flex-1 flex-col overflow-hidden"
      >
        <div className="flex flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5">
          {sessions.length > 0 ? (
            <NativeSelect
              size="sm"
              aria-label={t`切换历史对话`}
              className="min-w-0 flex-1 text-xs"
              disabled={chat.streaming || createSession.isPending}
              value={effectiveSessionId ?? ''}
              onChange={(event) => {
                const nextId = event.currentTarget.value;
                if (nextId !== '') {
                  setGlobalSessionId(nextId);
                  setTouchedProjectId(null);
                }
              }}
            >
              {sessions.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.title}
                </option>
              ))}
            </NativeSelect>
          ) : (
            <span className="text-xs text-neutral-600"><Trans>随时跨页面指挥查询、复盘与剪辑</Trans></span>
          )}
          <Button
            size="xs"
            variant="ghost"
            className="ml-auto flex-none gap-1"
            disabled={chat.streaming || createSession.isPending}
            onClick={() => void handleStartNewSession()}
          >
            <MessageSquarePlus className="size-3.5" aria-hidden="true" />
            <Trans>新建对话</Trans>
          </Button>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
          <ol className="flex list-none flex-col gap-3">
            {!agentStatus.isPending && !agentReady ? (
              <ConversationShell actor={t`系统`} tone="error">
                <div className="flex items-center gap-2 text-xs font-medium text-fail-text">
                  <CircleAlert className="size-4" aria-hidden="true" />
                  <Trans>还没配置 Agent 模型</Trans>
                </div>
                <p className="mt-1 text-sm text-neutral-600">
                  <Trans>连接模型后，Agent 即可帮你查比赛、做战术复盘并直接编排作品时间线。</Trans>
                </p>
                <Button
                  className="mt-2"
                  size="sm"
                  variant="secondary"
                  onClick={() => {
                    onClose();
                    onNavigate('/settings?section=ai&item=model');
                  }}
                >
                  <Trans>打开模型设置</Trans>
                </Button>
              </ConversationShell>
            ) : null}

            {agentReady && conversationEmpty ? (
              <li className="min-w-0">
                <Empty
                  headingLevel={3}
                  className="min-h-0 gap-1.5 border-0 bg-transparent px-0 py-2 [&_h3]:text-sm [&_p]:text-xs [&_p]:leading-snug"
                  icon={<Sparkles className="size-4 text-accent-600" strokeWidth={1.6} aria-hidden="true" />}
                  title={<Trans>想让 Agent 帮你做什么？</Trans>}
                  description={<Trans>无论你在浏览资料库、查看复盘还是准备剪辑，都可以直接用自然语言交给 Agent 完成。</Trans>}
                  actions={
                    <div className="flex w-full flex-wrap justify-center gap-1.5">
                      {routeContext.prompts.map((prompt) => (
                        <Button
                          key={prompt}
                          variant="secondary"
                          size="xs"
                          className="h-auto whitespace-normal border-divider bg-bg px-2.5 py-1 text-left font-medium text-text hover:not-disabled:border-neutral-400"
                          onClick={() => {
                            setDraftMessage(prompt);
                            inputRef.current?.focus();
                          }}
                        >
                          {prompt}
                        </Button>
                      ))}
                    </div>
                  }
                />
              </li>
            ) : null}

            {entries.map((entry) => (
              <ConversationEntry
                key={`global-entry:${entry.id}`}
                entry={entry}
                pendingConfirmationToolCallId={pendingConfirmationId}
                confirming={confirming}
                deliveryReady={deliveryGate.data?.ready === true}
                deliveryGatePending={deliveryGate.isPending && touchedProjectId !== null}
                canRecordAndExport
                onConfirmRecording={handleConfirmRecording}
                onConfirmExport={handleConfirmExport}
                onConfirmExternalExecution={handleConfirmExternal}
                onRejectConfirmation={handleRejectConfirmation}
                toolDecisions={toolDecisions}
                projectId={touchedProjectId}
                projectRevision={0}
                onOpenExternalUrl={(url) => nativeShell.openExternalUrl(url)}
              />
            ))}

            {chat.draft === '' ? null : (
              <ConversationShell actor="Agent" tone="agent">
                <AgentMarkdown onOpenExternalUrl={(url) => nativeShell.openExternalUrl(url)}>
                  {chat.draft}
                </AgentMarkdown>
              </ConversationShell>
            )}

            {chat.activity?.map((call) => (
              <ConversationShell key={`global-live-tool:${call.id}`} actor={t`Agent · 工具`} tone="tool">
                <ToolCallCard
                  call={call}
                  projectId={touchedProjectId}
                  projectRevision={0}
                />
              </ConversationShell>
            ))}
          </ol>
          <div ref={conversationEndRef} />
          {submissionError === null && chat.error === null ? null : (
            <ConversationError message={(submissionError ?? chat.error)!} />
          )}
        </div>

        {touchedProjectId === null ? null : (
          <div
            data-global-agent-project-handoff={touchedProjectId}
            className="flex flex-none items-center justify-between gap-2 border-t border-divider bg-accent-50 px-3 py-2 text-xs text-accent-700"
          >
            <span className="truncate font-medium"><Trans>Agent 已为你准备好作品时间线</Trans></span>
            <Button
              size="xs"
              variant="primary"
              className="gap-1"
              onClick={() => {
                const target = withSessionQuery(
                  `/projects/${encodeURIComponent(touchedProjectId)}`,
                  effectiveSessionId,
                );
                onClose();
                onNavigate(target);
              }}
            >
              <Trans>进入作品继续编辑</Trans>
              <ArrowRight className="size-3" aria-hidden="true" />
            </Button>
          </div>
        )}

        <footer className="flex-none border-t border-divider p-3">
          <div className="flex items-stretch gap-2">
            <div className="min-w-0 flex-1">
              <Textarea
                ref={inputRef}
                className="block rounded-md bg-bg text-base"
                rows={2}
                resize="none"
                aria-label={t`给全局 Agent 的指令`}
                value={draftMessage}
                disabled={composerDisabledReason !== undefined}
                disabledReason={composerDisabledReason}
                placeholder={!agentReady
                  ? t`先配置 Agent 模型`
                  : t`告诉 Agent 要查什么、复盘什么，或直接创建作品…`}
                onChange={(event) => setDraftMessage(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    submitDraft();
                  }
                }}
              />
            </div>
            <div className="flex flex-none items-stretch [&>span]:flex [&>span]:items-stretch">
              {chat.streaming ? (
                <Button
                  className="h-auto min-w-[var(--h-ctl-md)] px-3"
                  variant="secondary"
                  aria-label={t`停止 Agent`}
                  onClick={chat.cancel}
                >
                  <Square className="size-4" aria-hidden="true" />
                </Button>
              ) : (
                <Button
                  className="h-auto min-w-[var(--h-ctl-md)] px-3"
                  variant={draftMessage.trim() !== '' && composerDisabledReason === undefined ? 'primary' : 'secondary'}
                  aria-label={t`发送给全局 Agent`}
                  disabled={draftMessage.trim() === '' || composerDisabledReason !== undefined}
                  disabledReason={composerDisabledReason ?? (draftMessage.trim() === '' ? t`先写下你的指令` : undefined)}
                  onClick={submitDraft}
                >
                  <Send className="size-4" aria-hidden="true" />
                </Button>
              )}
            </div>
          </div>
        </footer>
      </div>
    </Drawer>
  );
}
