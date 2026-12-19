import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Check, ExternalLink, Film, Plus, Sparkles } from 'lucide-react';
import { useMemo, useState } from 'react';

import { useDemoList } from '../../data/demos';
import { dataErrorMessage } from '../../data/errors';
import { useMatchAnalysis } from '../../data/match';
import { useApplyProjectPatch } from '../../data/projects';
import { Empty, Skeleton } from '../../design/data';
import { Drawer, toast } from '../../design/feedback';
import { Badge, Button, NativeSelect, Seg, Surface } from '../../design/primitives';
import type { Project } from '../../shared/desktop/dto';
import type { Highlight } from '../../shared/desktop/viewModels';
import {
  CAPTURE_POST_ROLL_SECONDS,
  CAPTURE_PRE_ROLL_SECONDS,
  collectedClipsPatch,
  collectedClipsStart,
  type ProjectCollectedClip,
} from '../project/collectedClip';

type HighlightFilterCategory = 'all' | Highlight['category'];

function categoryLabel(category: Highlight['category']): string {
  switch (category) {
    case 'multi-kill':
      return t`多杀`;
    case 'clutch':
      return t`残局`;
    case 'entry':
      return t`首杀`;
    case 'utility':
      return t`道具`;
  }
}

export interface DemoHighlightPickerDrawerProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly project: Project;
  readonly onOpenFullLibrary: () => void;
  readonly onAddedClip?: ((startSeconds: number) => void) | undefined;
}

export function DemoHighlightPickerDrawer({
  open,
  onClose,
  project,
  onOpenFullLibrary,
  onAddedClip,
}: DemoHighlightPickerDrawerProps) {
  const demosQuery = useDemoList(
    { page: 1, page_size: 40, status: 'ready', sort: 'updated_desc' },
    { enabled: open },
  );
  const demos = demosQuery.data?.items ?? [];
  const preferredDemoId = project.document.settings.source_demo_ids.find((id) =>
    demos.some((demo) => demo.id === id),
  ) ?? demos[0]?.id ?? null;

  const [manualDemoId, setManualDemoId] = useState<string | null>(null);
  const [category, setCategory] = useState<HighlightFilterCategory>('all');
  const selectedDemoId = manualDemoId !== null && demos.some((demo) => demo.id === manualDemoId)
    ? manualDemoId
    : preferredDemoId;
  const selectedDemo = demos.find((demo) => demo.id === selectedDemoId) ?? null;

  const analysisQuery = useMatchAnalysis(open ? selectedDemoId : null, { enabled: open && selectedDemoId !== null });
  const analysis = analysisQuery.data;
  const applyPatch = useApplyProjectPatch();

  const existingHighlightIds = useMemo(() => {
    const ids = new Set<string>();
    for (const track of project.document.tracks) {
      for (const clip of track.clips) {
        if (clip.capture_intent?.highlight_id) {
          ids.add(clip.capture_intent.highlight_id);
        }
      }
    }
    return ids;
  }, [project.document.tracks]);

  const playerNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const player of analysis?.players ?? []) {
      map.set(player.id, player.name);
    }
    return map;
  }, [analysis?.players]);

  const filteredHighlights = useMemo(() => {
    const list = analysis?.highlights ?? [];
    if (category === 'all') return list;
    return list.filter((item) => item.category === category);
  }, [analysis?.highlights, category]);

  const handleQuickAdd = (highlight: Highlight) => {
    if (selectedDemo === null || analysis === undefined || applyPatch.isPending) return;
    const tickRate = analysis.tick_rate > 0 ? analysis.tick_rate : 64;
    const rawSpan = Math.max(0.5, (highlight.end_tick - highlight.start_tick) / tickRate);
    const durationSeconds = Number((rawSpan + CAPTURE_PRE_ROLL_SECONDS + CAPTURE_POST_ROLL_SECONDS).toFixed(3));
    const playerName = playerNameById.get(highlight.player_id) ?? null;
    const insertStart = collectedClipsStart(project);
    const collected: ProjectCollectedClip = {
      id: `picker:${highlight.id}`,
      demoId: selectedDemo.id,
      matchLabel: selectedDemo.display_name,
      kind: 'highlight',
      label: highlight.label,
      round: highlight.round,
      playerId: highlight.player_id,
      playerName,
      tickRate,
      highlightId: highlight.id,
      evidenceId: null,
      startTick: highlight.start_tick,
      endTick: highlight.end_tick,
      durationSeconds,
      addedAt: new Date().toISOString(),
    };

    applyPatch.mutate(collectedClipsPatch(project, [collected]), {
      onSuccess: () => {
        toast.success(t`已将「${highlight.label}」加入主轨道`);
        onAddedClip?.(insertStart);
      },
      onError: (error) => {
        toast.error(t`未能加入片段`, {
          description: dataErrorMessage(error) ?? undefined,
        });
      },
    });
  };

  return (
    <Drawer
      open={open}
      onClose={onClose}
      width="wide"
      title={
        <span className="inline-flex items-center gap-1.5">
          <Film className="size-4 text-accent-600" aria-hidden="true" />
          <Trans>挑选比赛高光</Trans>
        </span>
      }
      description={<Trans>一键加入时间线，实时 3D 预演</Trans>}
      footer={
        <Button size="sm" variant="secondary" className="gap-1.5" onClick={onOpenFullLibrary}>
          <ExternalLink className="size-3.5" aria-hidden="true" />
          <Trans>打开 Demo 资料库完整选材</Trans>
        </Button>
      }
    >
      <div data-demo-highlight-picker className="flex flex-col gap-3">
        {demosQuery.isPending ? (
          <div className="flex flex-col gap-2" role="status" aria-label={t`正在读取已分析比赛`}>
            <Skeleton className="h-8" />
            <Skeleton className="h-20" />
            <Skeleton className="h-20" />
          </div>
        ) : demos.length === 0 ? (
          <Empty
            headingLevel={3}
            icon={<Sparkles className="size-5 text-accent-600" aria-hidden="true" />}
            title={<Trans>还没有已分析完成的比赛</Trans>}
            description={<Trans>前往 Demo 资料库导入并分析一场比赛，就能在这里一键把多杀和残局拖进时间线。</Trans>}
            actions={
              <Button size="sm" variant="primary" onClick={onOpenFullLibrary}>
                <Trans>前往 Demo 资料库</Trans>
              </Button>
            }
          />
        ) : (
          <>
            <label className="flex flex-col gap-1 text-xs font-medium text-neutral-700">
              <Trans>选择已分析比赛</Trans>
              <NativeSelect
                size="sm"
                aria-label={t`选择已分析比赛`}
                value={selectedDemoId ?? ''}
                onChange={(event) => setManualDemoId(event.currentTarget.value)}
              >
                {demos.map((demo) => (
                  <option key={demo.id} value={demo.id}>
                    {demo.display_name} · {demo.map_name} ({demo.score_team_a}:{demo.score_team_b})
                  </option>
                ))}
              </NativeSelect>
            </label>

            <Seg<HighlightFilterCategory>
              name="highlight-picker-category"
              aria-label={t`筛选高光类型`}
              size="sm"
              fill
              value={category}
              onChange={setCategory}
              options={[
                { value: 'all', label: t`全部` },
                { value: 'multi-kill', label: t`多杀` },
                { value: 'clutch', label: t`残局` },
                { value: 'entry', label: t`首杀` },
                { value: 'utility', label: t`道具` },
              ]}
            />

            {analysisQuery.isPending ? (
              <div className="flex flex-col gap-2" role="status" aria-label={t`正在读取高光列表`}>
                <Skeleton className="h-16" />
                <Skeleton className="h-16" />
              </div>
            ) : filteredHighlights.length === 0 ? (
              <Empty
                headingLevel={3}
                className="min-h-32 py-4"
                title={<Trans>当前筛选下没有高光片段</Trans>}
                description={<Trans>切换上方筛选类型，或打开完整比赛复盘挑选任意回合与击杀。</Trans>}
                actions={
                  <Button size="sm" variant="secondary" onClick={() => setCategory('all')}>
                    <Trans>查看全部类型</Trans>
                  </Button>
                }
              />
            ) : (
              <ol className="flex list-none flex-col gap-2">
                {filteredHighlights.map((highlight) => {
                  const alreadyAdded = existingHighlightIds.has(highlight.id);
                  const playerName = playerNameById.get(highlight.player_id);
                  const tickRate = analysis && analysis.tick_rate > 0 ? analysis.tick_rate : 64;
                  const seconds = Math.max(
                    1,
                    Math.round((highlight.end_tick - highlight.start_tick) / tickRate + CAPTURE_PRE_ROLL_SECONDS + CAPTURE_POST_ROLL_SECONDS),
                  );
                  return (
                    <Surface asChild key={highlight.id} tone="subtle" padding="sm">
                      <li
                        data-picker-highlight-id={highlight.id}
                        className="flex items-center justify-between gap-3"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge size="sm" variant="accent">{categoryLabel(highlight.category)}</Badge>
                            <span className="font-mono text-xs text-neutral-600">R{highlight.round}</span>
                            {playerName === undefined ? null : (
                              <span className="truncate text-xs font-medium text-neutral-700">{playerName}</span>
                            )}
                            <span className="font-mono text-xs text-neutral-500">{seconds}s</span>
                          </div>
                          <p className="mt-1 truncate text-sm font-medium text-text">{highlight.label}</p>
                          {highlight.description.trim() === '' ? null : (
                            <p className="mt-0.5 truncate text-xs text-neutral-600">{highlight.description}</p>
                          )}
                        </div>
                        <Button
                          size="sm"
                          variant={alreadyAdded ? 'secondary' : 'primary'}
                          className="flex-none gap-1"
                          disabled={applyPatch.isPending}
                          onClick={() => handleQuickAdd(highlight)}
                        >
                          {alreadyAdded ? (
                            <>
                              <Check className="size-3.5" aria-hidden="true" />
                              <Trans>再次加入</Trans>
                            </>
                          ) : (
                            <>
                              <Plus className="size-3.5" aria-hidden="true" />
                              <Trans>加入时间轴</Trans>
                            </>
                          )}
                        </Button>
                      </li>
                    </Surface>
                  );
                })}
              </ol>
            )}
          </>
        )}
      </div>
    </Drawer>
  );
}
