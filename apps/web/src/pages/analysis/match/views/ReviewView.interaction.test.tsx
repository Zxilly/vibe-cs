/*
 * `interaction` project — match review commentary and citation navigation.
 */

import { fireEvent, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as MatchData from '../../../../data/match';
import {
  useGenerateMatchReview,
  useMatchAnalysis,
} from '../../../../data/match';
import type { MatchContextPatch } from '../workspaceContext';
import { ReviewView } from './ReviewView';
import { ANALYSIS, DEMO_ID, REVIEW_RESULT } from '../../../../test/fixtures/matchAnalysis';
import { mutationResult, queryResult, renderView, viewProps } from './test/renderView';

vi.mock('../../../../data/match', async (importOriginal) => {
  const actual = await importOriginal<typeof MatchData>();
  return {
    ...actual,
    useMatchAnalysis: vi.fn(),
    useGenerateMatchReview: vi.fn(),
  };
});

const generate = vi.fn();

beforeEach(() => {
  generate.mockReset();

  vi.mocked(useMatchAnalysis).mockReturnValue(queryResult(ANALYSIS) as never);
  vi.mocked(useGenerateMatchReview).mockReturnValue(mutationResult({ mutate: generate }) as never);
});

describe('生成 AI 点评', () => {
  it('retries the failed generation with the same scope instead of only dismissing its error', () => {
    const reset = vi.fn();
    vi.mocked(useGenerateMatchReview).mockReturnValue(mutationResult({ mutate: generate, reset, error: new Error('model unavailable') }) as never);
    renderView(<ReviewView.Body {...viewProps({ context: { player: 'kael' } })} />);
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(generate).toHaveBeenCalledTimes(1);
    expect(generate.mock.calls[0]?.[0]).toEqual({
      demoId: DEMO_ID,
      request: { scope: 'match', player_id: 'kael', highlight_ids: [], tone: 'analytical' },
    });
    expect(reset).not.toHaveBeenCalled();
  });

  it('sends the whole match at the tone the tag states', () => {
    renderView(<ReviewView.Body {...viewProps({ context: { player: 'kael' } })} />);

    fireEvent.click(screen.getByRole('button', { name: '生成 AI 点评' }));

    expect(generate).toHaveBeenCalledTimes(1);
    expect(generate.mock.calls[0]?.[0]).toEqual({
      demoId: DEMO_ID,
      request: { scope: 'match', player_id: 'kael', highlight_ids: [], tone: 'analytical' },
    });
  });

  it('takes a citation back to the target view with round and tick', () => {
    const updateContext = vi.fn<(patch: MatchContextPatch) => void>();
    vi.mocked(useGenerateMatchReview).mockReturnValue(
      mutationResult({ mutate: generate, data: REVIEW_RESULT }) as never,
    );
    renderView(<ReviewView.Body {...viewProps({ updateContext })} />);

    fireEvent.click(screen.getByRole('button', { name: /1v3 残局/u }));

    expect(updateContext).toHaveBeenCalledWith({
      view: 'highlights',
      highlight: 'h-21-clutch',
      round: 21,
      tick: 148_920,
    });
  });
});
