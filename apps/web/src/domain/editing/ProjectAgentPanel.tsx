import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  CircleAlert,
  Crosshair,
  Layers,
  MessageSquarePlus,
  Send,
  Sparkles,
  Square,
  Undo2,
} from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import { Empty } from '../../design/data';
import { Button, NativeSelect, Textarea, cn } from '../../design/primitives';
import {
  AgentMarkdown,
  ConversationEntry,
  ConversationError,
  ConversationShell,
} from './agentPanel/AgentConversationParts';
import { pendingConfirmationToolCall } from './agentPanel/agentPanelHelpers';
import { ToolCallCard } from './agentPanel/ToolCallCard';
import type {
  AgentCursorSummary,
  AgentPanelProps,
  AppExternalExecutionConfirmation,
  ExternalExecutionConfirmation,
  ProjectAgentConversation,
  ProjectAgentToolActivity,
  ProjectExecutionConfirmation,
  ToolDecisionEntry,
} from './agentPanel/types';
import { latestActiveAgentChangeGroup } from './projectHistory';
import { ProjectExecutionCard } from './ProjectExecutionCard';

export type {
  AgentCursorSummary,
  AgentPanelProps,
  AppExternalExecutionConfirmation,
  ExternalExecutionConfirmation,
  ProjectAgentConversation,
  ProjectAgentToolActivity,
  ProjectExecutionConfirmation,
};

export const AgentPanel = memo(function AgentPanel({
  draftMessage: message,
  onDraftChange: setMessage,
  showHeader = true,
  session,
  sessions,
  onSelectSession,
  chat,
  creatingSession,
  selectedClipId,
  onSend,
  changeGroups,
  agentReady,
  agentStatusPending,
  deliveryReady,
  deliveryGatePending,
  canRecordAndExport = false,
  externalExecutions,
  executionActionPending,
  onCancelExecution,
  onRetryExecution,
  retryExecutionDisabled,
  onOpenOutputs,
  onOpenAgentSettings,
  onOpenExternalUrl,
  confirming,
  projectId,
  projectRevision,
  canRevertReview = false,
  onRevertReview,
  onNewSession,
  agentCursor = null,
  followAgent = true,
  onToggleFollowAgent,
  crossLensChangeNotice = false,
  onSwitchToProLens,
  onConfirmRecording,
  onConfirmExport,
  onConfirmExternalExecution,
  onRejectConfirmation,
}: AgentPanelProps) {
  const [submissionError, setSubmissionError] = useState<string | null>(null);
  const conversationEnd = useRef<HTMLDivElement>(null);
  const messageInput = useRef<HTMLTextAreaElement>(null);
  const entries = session?.entries ?? [];
  const conversationEmpty = entries.length === 0
    && chat.draft === ''
    && (chat.activity === undefined || chat.activity.length === 0)
    && externalExecutions.length === 0;
  const examplePrompts = [
    t`把每个片段前面留 1 秒缓冲`,
    t`只保留击杀最多的三个片段`,
    t`给所有片段加上默认转场`,
  ];
  const composerDisabledReason = !agentReady
    ? t`先配置 Agent 模型`
    : chat.streaming
      ? t`Agent 正在回复`
      : creatingSession
        ? t`正在创建对话`
        : undefined;
  const pendingConfirmationToolCallId = pendingConfirmationToolCall(entries);
  const toolDecisions = new Map<string, ToolDecisionEntry>();
  for (const entry of entries) {
    if (entry.kind === 'tool_decision') toolDecisions.set(entry.tool_call_id, entry);
  }
  const latestAgentGroup = latestActiveAgentChangeGroup(changeGroups);
  const showUndoAgentEdit = !chat.streaming
    && pendingConfirmationToolCallId === null
    && latestAgentGroup !== null
    && onRevertReview !== undefined
    && canRevertReview;

  const submit = () => {
    const next = message.trim();
    if (next === '' || chat.streaming || creatingSession || !agentReady) return;
    setSubmissionError(null);
    setMessage('');
    void onSend(next, selectedClipId).catch((cause: unknown) => {
      setMessage(next);
      const detail = cause instanceof Error ? cause.message : String(cause);
      setSubmissionError(t`未能保存这次对话，请重试。${detail}`);
    });
  };

  useEffect(() => {
    if (conversationEmpty) return;
    conversationEnd.current?.scrollIntoView({ block: 'end' });
  }, [conversationEmpty, session?.id, entries.length, chat.draft, chat.activity?.length]);

  const canStartNewSession = onNewSession !== undefined && session !== null;
  const newSessionDisabledReason = chat.streaming
    ? t`请先停止当前回复后再新建对话`
    : creatingSession
      ? t`正在创建对话`
      : undefined;
  const canSwitchSession = onSelectSession !== undefined && sessions !== undefined && sessions.length > 1;
  return (
    <aside className={cn('flex min-h-0 min-w-0 flex-col bg-bg', showHeader && 'border-l border-divider')} aria-label={t`Agent 面板`}>
      {showHeader || canStartNewSession || canSwitchSession || onToggleFollowAgent !== undefined ? (
        <header className="flex h-[var(--h-panel-head)] flex-none items-center gap-1.5 border-b border-divider bg-surface-chrome px-2.5">
          {showHeader ? (
            <>
              <Sparkles className="size-3.5 flex-none text-neutral-500" aria-hidden="true" />
              <h2 className="flex-none text-xs font-semibold"><Trans>Agent</Trans></h2>
            </>
          ) : null}
          {canSwitchSession ? (
            <NativeSelect
              size="sm"
              aria-label={t`切换历史对话`}
              className="max-w-44 flex-1 text-xs"
              disabled={chat.streaming || creatingSession}
              value={session?.id ?? ''}
              onChange={(event) => {
                const nextId = event.currentTarget.value;
                if (nextId !== '') onSelectSession(nextId);
              }}
            >
              {session !== null && !sessions.some((item) => item.id === session.id) ? (
                <option value={session.id}>{session.title}</option>
              ) : null}
              {sessions.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.title}
                </option>
              ))}
            </NativeSelect>
          ) : !showHeader ? (
            <span className="truncate text-xs text-neutral-600"><Trans>当前对话</Trans></span>
          ) : null}
          <div className="ml-auto flex flex-none items-center gap-1">
            {onToggleFollowAgent !== undefined ? (
              <Button
                size="xs"
                variant={followAgent ? 'secondary' : 'ghost'}
                aria-pressed={followAgent}
                title={t`Agent 编辑或定位片段时自动跟随播放头（不会覆盖你的片段选中状态）`}
                onClick={onToggleFollowAgent}
                className="gap-1"
              >
                <Crosshair className="size-3" aria-hidden="true" />
                <Trans>跟随</Trans>
              </Button>
            ) : null}
            {canStartNewSession ? (
              <Button
                size="xs"
                variant="ghost"
                className="gap-1"
                disabled={newSessionDisabledReason !== undefined}
                disabledReason={newSessionDisabledReason}
                onClick={onNewSession}
              >
                <MessageSquarePlus className="size-3.5" aria-hidden="true" />
                <Trans>新建对话</Trans>
              </Button>
            ) : null}
          </div>
        </header>
      ) : null}
      {agentCursor === null ? null : (
        <div
          data-agent-cursor-banner
          className="flex flex-none items-center gap-2 border-b border-divider bg-accent-50 px-3 py-1.5 text-xs text-accent-700"
        >
          <Crosshair className="size-3.5 flex-none" aria-hidden="true" />
          <span className="min-w-0 flex-1 truncate">{agentCursor.label}</span>
        </div>
      )}
      {!crossLensChangeNotice ? null : (
        <div
          data-agent-cross-lens-notice
          className="flex flex-none items-center justify-between gap-2 border-b border-divider bg-neutral-50 px-3 py-1.5 text-xs text-neutral-700"
        >
          <span className="flex min-w-0 items-center gap-1.5 truncate">
            <Layers className="size-3.5 flex-none text-accent-700" aria-hidden="true" />
            <span className="truncate"><Trans>这组修改包含多轨或关键帧精细调整</Trans></span>
          </span>
          {onSwitchToProLens === undefined ? null : (
            <Button size="xs" variant="secondary" onClick={onSwitchToProLens}>
              <Trans>切到专业视图查看</Trans>
            </Button>
          )}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
        <ol className="flex list-none flex-col gap-3">
          {!agentStatusPending && !agentReady ? (
            <ConversationShell actor={t`系统`} tone="error">
              <div className="flex items-center gap-2 text-xs font-medium text-fail-text">
                <CircleAlert className="size-4" aria-hidden="true" />
                <Trans>还没配置 Agent 模型</Trans>
              </div>
              <p className="mt-1 text-sm text-neutral-600"><Trans>连接模型后即可开始。</Trans></p>
              <Button className="mt-2" size="sm" variant="secondary" onClick={onOpenAgentSettings}><Trans>打开模型设置</Trans></Button>
            </ConversationShell>
          ) : null}
          {agentReady && conversationEmpty ? (
            <li className="min-w-0">
              <Empty
                headingLevel={showHeader ? 3 : 2}
                className="min-h-0 gap-1 border-0 bg-transparent px-0 py-0.5 [&_h2]:text-sm [&_h3]:text-sm [&_p]:text-xs [&_p]:leading-snug"
                icon={<Sparkles className="size-4 text-accent-600" strokeWidth={1.6} aria-hidden="true" />}
                title={<Trans>还没有对话</Trans>}
                description={<Trans>用一句话说明要怎么调整这条作品，Agent 会直接修改时间线，你可随时一键撤销。</Trans>}
                actions={
                  <div className="flex w-full flex-wrap justify-center gap-1.5">
                    {examplePrompts.map((example) => (
                      <Button
                        key={example}
                        variant="secondary"
                        size="xs"
                        className="h-auto whitespace-normal border-divider bg-bg px-2.5 py-1 text-left font-medium text-text hover:not-disabled:border-neutral-400"
                        onClick={() => {
                          setMessage(example);
                          messageInput.current?.focus();
                        }}
                      >
                        {example}
                      </Button>
                    ))}
                  </div>
                }
              />
            </li>
          ) : null}
          {entries.map((entry) => (
            <ConversationEntry
              key={`entry:${entry.id}`}
              entry={entry}
              pendingConfirmationToolCallId={pendingConfirmationToolCallId}
              confirming={confirming}
              deliveryReady={deliveryReady}
              deliveryGatePending={deliveryGatePending}
              canRecordAndExport={canRecordAndExport}
              onConfirmRecording={onConfirmRecording}
              onConfirmExport={onConfirmExport}
              onConfirmExternalExecution={onConfirmExternalExecution}
              onRejectConfirmation={onRejectConfirmation}
              toolDecisions={toolDecisions}
              projectId={projectId}
              projectRevision={projectRevision}
              onOpenExternalUrl={onOpenExternalUrl}
            />
          ))}
          {chat.draft === '' ? null : (
            <ConversationShell actor="Agent" tone="agent">
              <AgentMarkdown onOpenExternalUrl={onOpenExternalUrl}>{chat.draft}</AgentMarkdown>
            </ConversationShell>
          )}
          {chat.activity?.map((call) => (
            <ConversationShell key={`live-tool:${call.id}`} actor={t`Agent · 工具`} tone="tool">
              <ToolCallCard call={call} projectId={projectId} projectRevision={projectRevision} />
            </ConversationShell>
          ))}
          {externalExecutions.map((execution) => (
            <ProjectExecutionCard
              key={execution.id}
              execution={execution}
              pending={executionActionPending}
              onCancel={onCancelExecution}
              onOpenOutputs={onOpenOutputs}
              onRetry={onRetryExecution}
              retryDisabled={retryExecutionDisabled?.(execution) ?? false}
            />
          ))}
          {showUndoAgentEdit ? (
            <ConversationShell actor="Agent" tone="delivery">
              <div className="flex items-center justify-between gap-2">
                <span className="min-w-0 truncate text-sm text-neutral-600">
                  <Trans>已应用修改：{latestAgentGroup.summary}</Trans>
                </span>
                <Button
                  className="flex-none gap-1"
                  size="xs"
                  variant="secondary"
                  disabled={confirming}
                  onClick={onRevertReview}
                >
                  <Undo2 className="size-3.5" aria-hidden="true" />
                  <Trans>撤销修改</Trans>
                </Button>
              </div>
            </ConversationShell>
          ) : null}
        </ol>
        <div ref={conversationEnd} />
        {submissionError === null && chat.error === null ? null : <ConversationError message={(submissionError ?? chat.error)!} />}
      </div>
      <footer className="border-t border-divider p-3">
        <div className="flex items-stretch gap-2">
          <div className="min-w-0 flex-1">
            <Textarea
              ref={messageInput}
              className="block rounded-md bg-bg text-base"
              rows={2}
              resize="none"
              aria-label={t`给 Agent 的指令`}
              value={message}
              disabled={composerDisabledReason !== undefined}
              disabledReason={composerDisabledReason}
              placeholder={!agentReady
                ? t`先配置 Agent 模型`
                : t`告诉 Agent 要调整什么…`}
              onChange={(event) => setMessage(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  submit();
                }
              }}
            />
          </div>
          <div className="flex flex-none items-stretch [&>span]:flex [&>span]:items-stretch">
            {chat.streaming ? (
              <Button className="h-auto min-w-[var(--h-ctl-md)] px-3" variant="secondary" aria-label={t`停止 Agent`} onClick={chat.cancel}><Square className="size-4" aria-hidden="true" /></Button>
            ) : (
              <Button
                className="h-auto min-w-[var(--h-ctl-md)] px-3"
                variant={message.trim() !== '' && composerDisabledReason === undefined ? 'primary' : 'secondary'}
                aria-label={t`发送给 Agent`}
                disabled={message.trim() === '' || composerDisabledReason !== undefined}
                disabledReason={composerDisabledReason ?? (message.trim() === '' ? t`先写下要调整什么` : undefined)}
                onClick={submit}
              ><Send className="size-4" aria-hidden="true" /></Button>
            )}
          </div>
        </div>
      </footer>
    </aside>
  );
});
