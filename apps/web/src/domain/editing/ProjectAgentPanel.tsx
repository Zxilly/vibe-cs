import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  CheckCircle2,
  ChevronRight,
  CircleAlert,
  CircleX,
  LoaderCircle,
  MessageSquarePlus,
  Send,
  Sparkles,
  Square,
  Undo2,
} from 'lucide-react';
import { memo, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';

import { Empty } from '../../design/data';
import { Drawer, toast } from '../../design/feedback';
import { ProjectExecutionCard } from './ProjectExecutionCard';
import { pendingDeliveryGroup } from './projectAgentReview';
import { Button, Surface, Textarea, cn } from '../../design/primitives';
import type {
  AgentSession,
  AgentSessionEntry,
  AgentToolCall,
  AgentToolCallStatus,
  JsonValue,
  ProjectChangeGroup,
} from '../../shared/desktop/dto';
import { deliveryDecisionChangeGroupId } from '../../shared/desktop/deliveryReview';
import type { ActivityItem } from '../../shared/desktop/viewModels';

export interface ProjectAgentToolActivity {
  readonly id: string;
  readonly name: string;
  readonly input: JsonValue;
  readonly output: JsonValue | null;
  readonly status: AgentToolCallStatus | 'running';
}

export interface ProjectAgentConversation {
  readonly streaming: boolean;
  readonly draft: string;
  readonly error: string | null;
  readonly activity?: readonly ProjectAgentToolActivity[] | undefined;
  readonly cancel: () => void;
}

export interface AgentPanelProps {
  readonly draftMessage: string;
  readonly onDraftChange: (message: string) => void;
  readonly showHeader?: boolean;
  readonly session: AgentSession | null;
  readonly chat: ProjectAgentConversation;
  readonly creatingSession: boolean;
  readonly selectedClipId: string | null;
  readonly onSend: (message: string, selectedClipId: string | null) => Promise<void>;
  readonly changeGroups: readonly ProjectChangeGroup[];
  readonly readOnly: boolean;
  readonly agentReady: boolean;
  readonly agentStatusPending: boolean;
  readonly deliveryReady: boolean;
  readonly deliveryGatePending: boolean;
  readonly externalExecutions: readonly ActivityItem[];
  readonly executionActionPending: boolean;
  readonly onCancelExecution: (execution: ActivityItem) => void | Promise<unknown>;
  readonly onRetryExecution?: ((execution: ActivityItem) => void) | undefined;
  readonly retryExecutionDisabled?: ((execution: ActivityItem) => boolean) | undefined;
  readonly onOpenOutputs: () => void;
  readonly onOpenAgentSettings: () => void;
  readonly onOpenExternalUrl: (url: string) => Promise<boolean>;
  readonly confirming: boolean;
  readonly projectId: string;
  readonly projectRevision: number;
  readonly canRevertReview?: boolean | undefined;
  readonly onRevertReview?: (() => void) | undefined;
  readonly onNewSession?: (() => void) | undefined;
  readonly onConfirmRecording: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onConfirmExport: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onRejectConfirmation: (toolCallId: string) => Promise<void>;
  readonly onAcceptDelivery: (changeGroupId: string) => Promise<void>;
  readonly onReturnDelivery: (
    changeGroupId: string,
    feedback: string,
    selectedClipId: string | null,
  ) => Promise<void>;
  readonly onDirectEdit: (changeGroupId: string, selectedClipId: string | null) => void | Promise<void>;
}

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

function ConversationEntry({
  entry,
  pendingConfirmationToolCallId,
  confirming,
  deliveryReady,
  deliveryGatePending,
  onConfirmRecording,
  onConfirmExport,
  onRejectConfirmation,
  toolDecisions,
  projectId,
  projectRevision,
  onOpenExternalUrl,
}: {
  readonly entry: AgentSessionEntry;
  readonly pendingConfirmationToolCallId: string | null;
  readonly confirming: boolean;
  readonly deliveryReady: boolean;
  readonly deliveryGatePending: boolean;
  readonly onConfirmRecording: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onConfirmExport: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onRejectConfirmation: (toolCallId: string) => Promise<void>;
  readonly toolDecisions: ReadonlyMap<string, ToolDecisionEntry>;
  readonly projectId: string;
  readonly projectRevision: number;
  readonly onOpenExternalUrl: (url: string) => Promise<boolean>;
}) {
  const [fullReplyOpen, setFullReplyOpen] = useState(false);
  if (entry.kind === 'user') {
    return (
      <ConversationShell actor={t`你`} at={entry.at} tone="human">
        <p className="whitespace-pre-wrap text-base">{entry.content}</p>
      </ConversationShell>
    );
  }
  if (entry.kind === 'tool_decision') {
    const changeGroupId = deliveryDecisionChangeGroupId(entry);
    if (changeGroupId === null) return null;
    return (
      <ConversationShell actor={t`你 · 交付审阅`} at={entry.at} tone="human">
        <p className="text-base font-medium">
          {entry.decision === 'approved' ? <Trans>已接受 Agent 修改</Trans> : <Trans>已要求 Agent 继续修改</Trans>}
        </p>
        <p className="mt-1 whitespace-pre-wrap text-base text-neutral-600">{entry.content}</p>
        <span className="mt-1 block font-mono text-xs text-neutral-600">{changeGroupId}</span>
      </ConversationShell>
    );
  }
  return (
    <ConversationShell actor="Agent" at={entry.at} tone={entry.status === 'failed' ? 'error' : 'agent'}>
      {entry.content.trim() === '' ? null : (
        entry.content.length > 600 ? <>
          {/* The preview is the same rendered Markdown as the full reply, cut by
              height rather than by character count so no `**` or backtick pair
              is split and no raw marker leaks into the conversation. */}
          <div className="relative max-h-48 overflow-hidden" data-agent-reply-preview>
            <AgentMarkdown onOpenExternalUrl={onOpenExternalUrl}>{entry.content}</AgentMarkdown>
            <div className="pointer-events-none absolute inset-x-0 bottom-0 h-8 bg-linear-to-t from-bg to-transparent" aria-hidden="true" />
          </div>
          <Button className="mt-2" size="sm" variant="ghost" onClick={() => setFullReplyOpen(true)}><Trans>查看完整回复</Trans></Button>
          <Drawer open={fullReplyOpen} title={<Trans>Agent · 完整回复</Trans>} width="wide" onClose={() => setFullReplyOpen(false)}>
            <AgentMarkdown onOpenExternalUrl={onOpenExternalUrl}>{entry.content}</AgentMarkdown>
          </Drawer>
        </> : <AgentMarkdown onOpenExternalUrl={onOpenExternalUrl}>{entry.content}</AgentMarkdown>
      )}
      {entry.tool_calls.map((call) => (
        <ToolCallCard
          key={`${entry.id}:tool:${call.id}`}
          call={call}
          confirmationActive={call.id === pendingConfirmationToolCallId}
          confirming={confirming}
          deliveryReady={deliveryReady}
          deliveryGatePending={deliveryGatePending}
          onConfirmRecording={onConfirmRecording}
          onConfirmExport={onConfirmExport}
          onRejectConfirmation={onRejectConfirmation}
          decision={toolDecisions.get(call.id) ?? null}
          projectId={projectId}
          projectRevision={projectRevision}
        />
      ))}
      {entry.status === 'failed' && entry.error !== null ? <ConversationError message={entry.error} /> : null}
    </ConversationShell>
  );
}

/** Markdown elements in the panel's type scale. Module-level, so a streamed draft re-renders them in place. */
const MARKDOWN_ELEMENTS = {
  p: ({ children: content }) => <p className="mb-2 whitespace-pre-wrap text-base last:mb-0">{content}</p>,
  ul: ({ children: content }) => <ul className="mb-2 list-disc space-y-1 pl-4 text-base last:mb-0">{content}</ul>,
  ol: ({ children: content }) => <ol className="mb-2 list-decimal space-y-1 pl-4 text-base last:mb-0">{content}</ol>,
  strong: ({ children: content }) => <strong className="font-semibold text-text">{content}</strong>,
  code: ({ children: content }) => <code className="rounded-sm bg-neutral-100 px-1 font-mono text-xs">{content}</code>,
  table: ({ children: content }) => <div className="mb-2 overflow-x-auto last:mb-0"><table className="w-full border-collapse text-left text-xs leading-5">{content}</table></div>,
  th: ({ children: content }) => <th className="border border-divider bg-neutral-50 px-2 py-1.5 font-semibold text-text">{content}</th>,
  td: ({ children: content }) => <td className="border border-divider px-2 py-1.5 align-top text-neutral-700">{content}</td>,
} satisfies Components;

function AgentMarkdown({
  children,
  onOpenExternalUrl,
}: {
  readonly children: string;
  readonly onOpenExternalUrl: (url: string) => Promise<boolean>;
}) {
  const components = useMemo<Components>(() => ({
    ...MARKDOWN_ELEMENTS,
    // oxlint-disable-next-line react/no-unstable-nested-components -- memoized on the one callback it closes over
    a: ({ children: content, href }) => (
      <a
        className="text-accent-700 underline underline-offset-2 hover:text-accent-700"
        href={href}
        rel="noreferrer"
        onClick={(event) => {
          event.preventDefault();
          const target = href ?? '';
          void onOpenExternalUrl(target).then((opened) => {
            if (!opened) toast.error(t`无法安全打开这个链接`, { description: target });
          }).catch(() => toast.error(t`无法打开这个链接`, { description: target }));
        }}
      >
        {content}
      </a>
    ),
  }), [onOpenExternalUrl]);
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
      {children}
    </ReactMarkdown>
  );
}

function ConversationShell({
  actor,
  at,
  tone,
  children,
}: {
  readonly actor: string;
  readonly at?: string | undefined;
  readonly tone: 'agent' | 'human' | 'tool' | 'status' | 'delivery' | 'error';
  readonly children: ReactNode;
}) {
  return (
    <li className="min-w-0">
      <div className={cn(
        'min-w-0 break-words',
        tone === 'human' && 'border-l-2 border-divider pl-3',
        (tone === 'status' || tone === 'delivery') && 'border-t border-divider pt-3',
      )}>
        {tone === 'human' || at !== undefined ? <header className="mb-1 flex items-center gap-2 text-xs text-neutral-500">
          {tone === 'human' ? <span className="font-medium text-neutral-600">{actor}</span> : null}
          {at === undefined ? null : <time className="ml-auto" dateTime={at}>{conversationTime(at)}</time>}
        </header> : null}
        {children}
      </div>
    </li>
  );
}

function ConversationError({ message }: { readonly message: string }) {
  return (
    <details className="mt-2 min-w-0 text-base">
      <summary className="cursor-pointer select-none text-fail-text"><Trans>操作未完成，查看错误详情</Trans></summary>
      <p className="mt-2 break-words whitespace-pre-wrap text-neutral-600">{message}</p>
    </details>
  );
}

function ToolCallCard({
  call,
  decision = null,
  confirmationActive = false,
  confirming = false,
  deliveryReady = false,
  deliveryGatePending = false,
  onConfirmRecording,
  onConfirmExport,
  onRejectConfirmation,
  projectId,
  projectRevision,
}: {
  readonly call: AgentToolCall | ProjectAgentToolActivity;
  readonly decision?: ToolDecisionEntry | null | undefined;
  readonly confirmationActive?: boolean | undefined;
  readonly confirming?: boolean | undefined;
  readonly deliveryReady?: boolean | undefined;
  readonly deliveryGatePending?: boolean | undefined;
  readonly onConfirmRecording?: ((toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>) | undefined;
  readonly onConfirmExport?: ((toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>) | undefined;
  readonly onRejectConfirmation?: ((toolCallId: string) => Promise<void>) | undefined;
  readonly projectId: string;
  readonly projectRevision: number;
}) {
  const confirmation = confirmationOf(call);
  const confirmationStale = confirmation !== null
    && (confirmation.projectId !== projectId || confirmation.baseRevision !== projectRevision);
  const running = call.status === 'running';
  const failed = call.status === 'failed';
  const awaitingDecision = confirmation !== null && decision === null;
  const rejected = decision?.decision === 'rejected';
  const approved = decision?.decision === 'approved';
  const exportBlocked = awaitingDecision
    && confirmation?.action === 'export'
    && (deliveryGatePending || !deliveryReady);
  return (
    <Surface asChild>
      <article className={cn(
        'mt-2 min-w-0 rounded-md px-3 py-2 text-xs',
        awaitingDecision && 'border-warn-border',
      )} data-tool-call-id={call.id} data-tool-call-status={decision?.decision ?? call.status} data-tool-call-decision={decision?.decision}>
      <details className="group">
        <summary className="flex cursor-pointer list-none select-none items-center gap-2 [&>svg]:shrink-0 [&::-webkit-details-marker]:hidden" title={t`查看工具详情`}>
          {rejected
            ? <CircleX className="size-4 text-neutral-500" aria-hidden="true" />
            : awaitingDecision
            ? <CircleAlert className="size-4 text-warn-text" aria-hidden="true" />
            : failed
              ? <CircleAlert className="size-4 text-fail-text" aria-hidden="true" />
              : running
                ? <LoaderCircle className="size-4 animate-spin text-accent-700" aria-hidden="true" />
                : <CheckCircle2 className="size-4 text-ok" aria-hidden="true" />}
          <span className="min-w-0 flex-1 truncate text-sm font-medium" title={toolLabel(call)}>{toolLabel(call)}</span>
          <span className={cn('ml-auto shrink-0 text-xs', awaitingDecision ? 'text-warn-text' : failed ? 'text-fail-text' : running ? 'text-accent-700' : 'text-neutral-500')}>
            {rejected ? <Trans>已拒绝</Trans>
              : approved ? <Trans>已允许</Trans>
              : awaitingDecision
                ? confirmationActive ? <Trans>等待你确认</Trans> : <Trans>等待确认</Trans>
              : failed ? <Trans>执行失败</Trans> : running ? <Trans>执行中</Trans> : <Trans>已完成</Trans>}
          </span>
          <ChevronRight className="size-3 text-neutral-400 transition-transform group-open:rotate-90" aria-hidden="true" />
        </summary>
        <pre className="mt-2 max-h-48 overflow-auto break-words whitespace-pre-wrap bg-neutral-50 p-2 font-mono text-xs">{JSON.stringify({ input: call.input, output: call.output, decision }, null, 2)}</pre>
      </details>
      {failed || running || awaitingDecision || decision !== null ? <p className="mt-2 text-base text-neutral-600">{decision?.content ?? toolSummary(call)}</p> : null}
      {!awaitingDecision || !confirmationActive ? null : (
        <div className="mt-2 border-t border-divider pt-2 text-base">
          <p className="font-medium"><Trans>需要你的确认</Trans></p>
          <p className="mt-1 text-neutral-600">
            {confirmation.action === 'recording'
              ? <Trans>缺失片段已排好录制任务，确认后开始录制。</Trans>
              : <Trans>成片已准备好导出，确认后开始写出 MP4。</Trans>}
          </p>
          {!confirmationStale ? null : (
            <p className="mt-2 text-warn-text">
              <Trans>作品版本已变化，这次请求已经过期。请拒绝后让 Agent 重新请求。</Trans>
            </p>
          )}
          {!exportBlocked ? null : (
            <p className="mt-2 text-warn-text">
              {deliveryGatePending
                ? <Trans>正在检查当前作品能否交付。</Trans>
                : <Trans>时间线仍有未就绪素材；先录制、重录或重新链接后才能允许导出。</Trans>}
            </p>
          )}
          <div className="mt-2 flex flex-wrap gap-2">
            <Button
              size="sm"
              variant="primary"
              disabled={confirming || exportBlocked || confirmationStale}
              disabledReason={confirmationStale
                ? t`作品版本已变化，请拒绝后让 Agent 重新请求`
                : exportBlocked
                  ? (deliveryGatePending ? t`正在检查交付状态` : t`时间线仍有未就绪素材`)
                  : confirming
                    ? t`正在处理确认请求`
                    : undefined}
              onClick={() => void (confirmation.action === 'recording'
                ? onConfirmRecording?.(call.id, confirmation)
                : onConfirmExport?.(call.id, confirmation))?.catch((cause: unknown) => {
                  const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
                  toast.error(confirmation.action === 'recording' ? t`启动录制失败` : t`启动导出失败`, { description: detail });
                })}
            >
              {confirmation.action === 'recording' ? <Trans>允许录制</Trans> : <Trans>允许导出</Trans>}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={confirming}
              onClick={() => void onRejectConfirmation?.(call.id)?.catch((cause: unknown) => {
                const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
                toast.error(t`没能记录拒绝决定`, { description: detail });
              })}
            >
              <Trans>拒绝</Trans>
            </Button>
          </div>
        </div>
      )}
      </article>
    </Surface>
  );
}

type ToolDecisionEntry = Extract<AgentSessionEntry, { readonly kind: 'tool_decision' }>;

function pendingConfirmationToolCall(entries: readonly AgentSessionEntry[]): string | null {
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

export interface ExternalExecutionConfirmation {
  readonly action: 'recording' | 'export';
  readonly projectId: string;
  readonly baseRevision: number;
  readonly clipIds: string[];
}

function confirmationOf(call: AgentToolCall | ProjectAgentToolActivity): ExternalExecutionConfirmation | null {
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

function toolLabel(call: AgentToolCall | ProjectAgentToolActivity): string {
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

function toolSummary(call: AgentToolCall | ProjectAgentToolActivity): string {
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

function conversationTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}
