import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo, useState, type ReactNode } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';

import { Drawer, toast } from '../../../design/feedback';
import { Button, cn } from '../../../design/primitives';
import { deliveryDecisionChangeGroupId } from '../../../shared/desktop/deliveryReview';
import type { AgentSessionEntry } from '../../../shared/desktop/dto';
import { conversationTime } from './agentPanelHelpers';
import { ToolCallCard } from './ToolCallCard';
import type { ExternalExecutionConfirmation, ToolDecisionEntry } from './types';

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

export function AgentMarkdown({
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

export function ConversationShell({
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

export function ConversationError({ message }: { readonly message: string }) {
  return (
    <details className="mt-2 min-w-0 text-base">
      <summary className="cursor-pointer select-none text-fail-text"><Trans>操作未完成，查看错误详情</Trans></summary>
      <p className="mt-2 break-words whitespace-pre-wrap text-neutral-600">{message}</p>
    </details>
  );
}

export function ConversationEntry({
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
