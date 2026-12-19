import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';

import { useMatchAnalysis } from '../../../../data/match';
import { Badge, Button } from '../../../../design/primitives';
import {
  HIGHLIGHT_KIND,
  formatTickRangeSeconds,
  type HighlightKind,
} from '../../../../domain/match';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchViewProps } from '../viewContract';
import { HighlightPreview } from './HighlightPreview';
import {
  currentHighlightId,
  filterHighlights,
  highlightSelection,
  matchHighlights,
  visibleSelection,
} from './highlightModel';

export type FilterValue = 'all' | HighlightKind;

export interface HighlightBatch {
  readonly filter: FilterValue;
  readonly setFilter: (next: FilterValue) => void;
  readonly selected: ReadonlySet<string>;
  readonly setSelected: (next: ReadonlySet<string> | ((current: ReadonlySet<string>) => ReadonlySet<string>)) => void;
  /** The Inspector preview's play state: the list's Space and the preview's
      button are one control. */
  readonly previewPlaying: boolean;
  readonly setPreviewPlaying: (playing: boolean) => void;
}

export const NO_BATCH: HighlightBatch = {
  filter: 'all',
  setFilter: () => undefined,
  selected: new Set(),
  setSelected: () => undefined,
  previewPlaying: false,
  setPreviewPlaying: () => undefined,
};
export const HighlightBatchContext = createContext<HighlightBatch>(NO_BATCH);

export function HighlightBatchProvider({ children }: { readonly children: ReactNode }) {
  const [filter, setFilter] = useState<FilterValue>('all');
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [previewPlaying, setPreviewPlaying] = useState(false);
  const batch = useMemo<HighlightBatch>(
    () => ({ filter, setFilter, selected, setSelected, previewPlaying, setPreviewPlaying }),
    [filter, selected, previewPlaying],
  );
  return <HighlightBatchContext.Provider value={batch}>{children}</HighlightBatchContext.Provider>;
}

export function HighlightsInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const { i18n } = useLingui();
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  const highlights = useMemo(() => matchHighlights(analysis.data), [analysis.data]);
  const { filter, selected, setSelected, previewPlaying, setPreviewPlaying } = useContext(HighlightBatchContext);
  const visible = useMemo(
    () => filterHighlights(highlights, filter === 'all' ? null : filter),
    [highlights, filter],
  );
  const batch = useMemo(() => visibleSelection(selected, visible), [selected, visible]);
  const candidateId = context.highlight ?? currentHighlightId(highlights, context.round, context.tick, context.player);
  const currentId = candidateId !== null && visible.some((entry) => entry.id === candidateId)
    ? candidateId
    : visible[0]?.id ?? null;
  const highlight = visible.find((entry) => entry.id === currentId) ?? null;
  const previewTarget = highlight ?? batch[0] ?? null;

  if (batch.length > 0) {
    return (
      <MatchInspectorPanel
        title={<Trans>已选 {batch.length} 条高光</Trans>}
        summary={<Trans>勾选的 {batch.length} 条会一起加入</Trans>}
        addToVideo={addToVideo}
        addLabel={<Trans>把已选 {batch.length} 条加入作品</Trans>}
        batch={batch.map(highlightSelection)}
        collapsed={collapsed}
        secondaryActions={
          <Button variant="secondary" size="sm" grow onClick={() => setSelected(new Set())}>
            <Trans>清空选择</Trans>
          </Button>
        }
      >
        {previewTarget === null ? null : (
          <div className="mb-4">
            <HighlightPreview
              demoId={demoId}
              highlight={previewTarget}
              playing={previewPlaying}
              onPlayingChange={setPreviewPlaying}
            />
          </div>
        )}
        <ul data-highlights-batch="" className="flex list-none flex-col gap-2 text-sm">
          {batch.map((entry) => (
            <li key={entry.id} className="flex items-baseline gap-2">
              <span className="flex-none font-mono text-xs text-neutral-700">R{entry.round}</span>
              <span className="min-w-0 truncate">
                {entry.subject === undefined ? null : <>{entry.subject} · </>}
                {entry.label ?? i18n._(HIGHLIGHT_KIND[entry.kind].label)}
              </span>
            </li>
          ))}
        </ul>
      </MatchInspectorPanel>
    );
  }

  if (highlight === null) {
    return (
      <MatchInspectorPanel
        title={<Trans>未选中高光</Trans>}
        summary={<Trans>共 {highlights.length} 条高光</Trans>}
        addToVideo={addToVideo}
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          {highlights.length === 0 ? (
            <Trans>这场比赛没有检出高光，这里没有可以加入作品的片段。</Trans>
          ) : (
            <Trans>选择高光查看详情。</Trans>
          )}
        </p>
      </MatchInspectorPanel>
    );
  }

  const seconds = formatTickRangeSeconds(highlight.startTick, highlight.endTick, highlight.tickRate);

  return (
    <MatchInspectorPanel
      title={<Trans>选中：第 {highlight.round} 回合的高光</Trans>}
      summary={<>{highlight.subject} · {highlight.label ?? i18n._(HIGHLIGHT_KIND[highlight.kind].label)}</>}
      addToVideo={addToVideo}
      addLabel={<Trans>把这条高光加入作品</Trans>}
      selection={highlightSelection(highlight)}
      openLabel={<Trans>高光预览</Trans>}
      secondaryActions={
        <Button
          variant="secondary"
          size="sm"
          grow
          onClick={() => updateContext({
            view: 'replay',
            highlight: highlight.id,
            round: highlight.round,
            tick: highlight.startTick,
            player: highlight.playerId ?? null,
          })}
        >
          <Trans>2D 回放</Trans>
        </Button>
      }
      collapsed={collapsed}
    >
      <HighlightPreview
        demoId={demoId}
        highlight={highlight}
        playing={previewPlaying}
        onPlayingChange={setPreviewPlaying}
      />
      <dl className="mt-4 flex flex-col gap-3 text-sm">
        <Row label={<Trans>类型</Trans>}>
          <Badge variant="accent">{highlight.label ?? i18n._(HIGHLIGHT_KIND[highlight.kind].label)}</Badge>
        </Row>
        {highlight.subject === undefined ? null : (
          <Row label={<Trans>选手</Trans>}>{highlight.subject}</Row>
        )}
        {highlight.description === undefined ? null : (
          <Row label={<Trans>说明</Trans>}>{highlight.description}</Row>
        )}
        <Row label={<Trans>时长</Trans>}>
          <Trans>{seconds} 秒</Trans>
        </Row>
      </dl>
    </MatchInspectorPanel>
  );
}

function Row({ label, children }: { readonly label: ReactNode; readonly children: ReactNode }) {
  return (
    <div className="flex flex-col gap-1">
      <dt className="font-heading text-xs tracking-caps text-neutral-600">{label}</dt>
      <dd className="min-w-0 break-words text-base leading-normal text-text">{children}</dd>
    </div>
  );
}
