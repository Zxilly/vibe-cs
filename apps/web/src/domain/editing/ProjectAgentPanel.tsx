import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  CircleAlert,
  LoaderCircle,
  MessageSquarePlus,
  Send,
  Sparkles,
  Square,
  Undo2,
} from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import { Empty } from '../../design/data';
import { toast } from '../../design/feedback';
import { Button, Textarea, cn } from '../../design/primitives';
import {
  AgentMarkdown,
  ConversationEntry,
  ConversationError,
  ConversationShell,
} from './agentPanel/AgentConversationParts';
import { pendingConfirmationToolCall } from './agentPanel/agentPanelHelpers';
import { ToolCallCard } from './agentPanel/ToolCallCard';
import type {
  AgentPanelProps,
  ExternalExecutionConfirmation,
  ProjectAgentConversation,
  ProjectAgentToolActivity,
  ToolDecisionEntry,
} from './agentPanel/types';
import { pendingDeliveryGroup } from './projectAgentReview';
import { ProjectExecutionCard } from './ProjectExecutionCard';

export type {
  AgentPanelProps,
  ExternalExecutionConfirmation,
  ProjectAgentConversation,
  ProjectAgentToolActivity,
};

export const AgentPanel = memo(function AgentPanel({
  draftMessage: message,
  onDraftChange: setMessage,
  showHeader = true,
  session,
  chat,
  creatingSession,
  selectedClipId,
  onSend,
  changeGroups,
  readOnly,
  agentReady,
  agentStatusPending,
  deliveryReady,
  deliveryGatePending,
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
  onConfirmRecording,
  onConfirmExport,
  onRejectConfirmation,
  onAcceptDelivery,
  onReturnDelivery,
  onDirectEdit,
}: AgentPanelProps) {
  const [submissionError, setSubmissionError] = useState<string | null>(null);
  const [returningChangeGroupId, setReturningChangeGroupId] = useState<string | null>(null);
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
    : readOnly
      ? t`Agent 正在编辑，完成后才能继续对话`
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
  const reviewGroup = pendingDeliveryGroup(changeGroups, session);
  const hasEditReview = !chat.streaming
    && pendingConfirmationToolCallId === null
    && reviewGroup !== null
    && entries.toReversed().some((entry) => entry.kind === 'assistant' && entry.status === 'completed');
  const submit = () => {
    const next = message.trim();
    if (next === '' || chat.streaming || creatingSession || readOnly || !agentReady) return;
    setSubmissionError(null);
    setMessage('');
    const changeGroupId = returningChangeGroupId;
    setReturningChangeGroupId(null);
    void (changeGroupId === null
      ? onSend(next, selectedClipId)
      : onReturnDelivery(changeGroupId, next, selectedClipId)).catch((cause: unknown) => {
        setMessage(next);
        setReturningChangeGroupId(changeGroupId);
        const detail = cause instanceof Error ? cause.message : String(cause);
        setSubmissionError(t`未能保存这次对话，请重试。${detail}`);
      });
  };
  useEffect(() => {
    if (returningChangeGroupId !== null && reviewGroup?.id !== returningChangeGroupId) {
      // oxlint-disable-next-line react/set-state-in-effect -- drops the returning marker once the review group it waited for is gone
      setReturningChangeGroupId(null);
    }
  }, [returningChangeGroupId, reviewGroup?.id]);
  useEffect(() => {
    if (conversationEmpty) return;
    conversationEnd.current?.scrollIntoView({ block: 'end' });
  }, [conversationEmpty, session?.id, entries.length, chat.draft, chat.activity?.length]);
  const reportActionError = (title: string) => (cause: unknown) => {
    const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
    toast.error(title, { description: detail });
  };
  const canStartNewSession = onNewSession !== undefined && session !== null;
  const newSessionDisabledReason = chat.streaming
    ? t`请先停止当前回复后再新建对话`
    : readOnly
      ? t`Agent 正在编辑，完成后才能新建对话`
      : creatingSession
        ? t`正在创建对话`
        : undefined;
  return (
    <aside className={cn('flex min-h-0 min-w-0 flex-col bg-bg', showHeader && 'border-l border-divider')} aria-label={t`Agent 面板`}>
      {showHeader || canStartNewSession ? (
        <header className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3">
          {showHeader ? (
            <>
              <Sparkles className="size-3.5 text-neutral-500" aria-hidden="true" />
              <h2 className="text-xs font-semibold"><Trans>Agent</Trans></h2>
            </>
          ) : (
            <span className="truncate text-xs text-neutral-600"><Trans>当前对话</Trans></span>
          )}
          {canStartNewSession ? (
            <Button
              size="sm"
              variant="ghost"
              className="ml-auto gap-1"
              disabled={newSessionDisabledReason !== undefined}
              disabledReason={newSessionDisabledReason}
              onClick={onNewSession}
            >
              <MessageSquarePlus className="size-3.5" aria-hidden="true" />
              <Trans>新建对话</Trans>
            </Button>
          ) : null}
        </header>
      ) : null}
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
          {agentReady && !readOnly && conversationEmpty ? (
            <li className="min-w-0">
              <Empty
                headingLevel={showHeader ? 3 : 2}
                className="min-h-0 gap-1 border-0 bg-transparent px-0 py-0.5 [&_h2]:text-sm [&_h3]:text-sm [&_p]:text-xs [&_p]:leading-snug"
                icon={<Sparkles className="size-4 text-accent-600" strokeWidth={1.6} aria-hidden="true" />}
                title={<Trans>还没有对话</Trans>}
                description={<Trans>用一句话说明要怎么调整这条作品，Agent 会直接修改时间线并等你检查。</Trans>}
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
              onConfirmRecording={onConfirmRecording}
              onConfirmExport={onConfirmExport}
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
          {readOnly ? (
            <ConversationShell actor="Agent" tone="status">
              <div className="flex items-center gap-2 text-xs font-medium text-accent-700">
                <LoaderCircle className="size-4 animate-spin" aria-hidden="true" />
                <Trans>Agent 正在编辑 · 你暂时只能查看</Trans>
              </div>
              <p className="mt-1 text-base text-neutral-600"><Trans>你仍可查看预览和时间轴。Agent 完成后即可继续编辑。</Trans></p>
            </ConversationShell>
          ) : null}
          {hasEditReview ? (
            <ConversationShell actor="Agent" tone="delivery">
              <p className="text-base font-medium"><Trans>这组修改已应用到时间线，请检查效果。</Trans></p>
              <div className="mt-2 grid gap-1.5">
                <Button className="w-full" size="sm" variant="primary" disabled={confirming} onClick={() => {
                  setReturningChangeGroupId(null);
                  if (reviewGroup !== null) {
                    void onAcceptDelivery(reviewGroup.id).catch(reportActionError(t`没能记录接受修改`));
                  }
                }}><Trans>接受修改</Trans></Button>
                <div className="flex flex-wrap gap-1.5">
                  <Button className="flex-1" size="sm" variant="ghost" disabled={confirming} onClick={() => {
                    if (reviewGroup === null) return;
                    setReturningChangeGroupId(reviewGroup.id);
                    globalThis.setTimeout(() => messageInput.current?.focus(), 0);
                  }}><Trans>退回修改</Trans></Button>
                  <Button className="flex-1" size="sm" variant="ghost" disabled={readOnly || confirming} onClick={() => {
                    setReturningChangeGroupId(null);
                    if (reviewGroup !== null) {
                      void Promise.resolve(onDirectEdit(reviewGroup.id, selectedClipId))
                        .catch(reportActionError(t`没能记录接管编辑`));
                    }
                  }}><Trans>直接修改</Trans></Button>
                  {onRevertReview === undefined ? null : (
                    <Button
                      className="flex-1 gap-1"
                      size="sm"
                      variant="secondary"
                      disabled={readOnly || confirming || !canRevertReview}
                      disabledReason={readOnly
                        ? t`Agent 正在编辑`
                        : !canRevertReview
                          ? t`没有可撤销的时间线修改`
                          : undefined}
                      onClick={() => {
                        setReturningChangeGroupId(null);
                        onRevertReview();
                      }}
                    >
                      <Undo2 className="size-3.5" aria-hidden="true" />
                      <Trans>撤销修改</Trans>
                    </Button>
                  )}
                </div>
              </div>
            </ConversationShell>
          ) : null}
        </ol>
        <div ref={conversationEnd} />
        {submissionError === null && chat.error === null ? null : <ConversationError message={(submissionError ?? chat.error)!} />}
      </div>
      <footer className="border-t border-divider p-3">
        {returningChangeGroupId === null ? null : (
          <div className="mb-2 flex items-center gap-2 text-xs text-neutral-600">
            <span><Trans>说明需要 Agent 修改什么</Trans></span>
            <Button className="ml-auto" size="sm" variant="ghost" onClick={() => {
              setReturningChangeGroupId(null);
            }}><Trans>取消</Trans></Button>
          </div>
        )}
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
                // Enter sends; Shift+Enter keeps a line break for a longer brief.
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
                aria-label={returningChangeGroupId === null ? t`发送给 Agent` : t`发送修改意见`}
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
