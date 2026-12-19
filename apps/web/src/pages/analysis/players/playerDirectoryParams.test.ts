import { describe, expect, it } from 'vitest';

import type { PlayerDirectorySort } from '../../../data/keys';
import {
  DEFAULT_PLAYER_DIRECTION,
  DEFAULT_PLAYER_SORT,
  PLAYER_COMPARE_LIMIT,
  PLAYER_PAGE_SIZE,
  PLAYER_SORTS,
  readPlayerDirectory,
  reconcileCompare,
  toPlayerQuery,
  writePlayerDirectory,
  type PlayerDirectoryState,
} from './playerDirectoryParams';

function read(search: string): PlayerDirectoryState {
  return readPlayerDirectory(new URLSearchParams(search));
}

const DEFAULT_STATE: PlayerDirectoryState = {
  search: '',
  sort: DEFAULT_PLAYER_SORT,
  direction: DEFAULT_PLAYER_DIRECTION,
  page: 1,
  compare: [],
  activeId: '',
};

describe('playerDirectoryParams', () => {
  it('pages at 20, caps comparison at 2, and defaults to K/D descending', () => {
    expect(PLAYER_PAGE_SIZE).toBe(20);
    expect(PLAYER_COMPARE_LIMIT).toBe(2);
    expect(read('')).toEqual(DEFAULT_STATE);
    expect(DEFAULT_STATE.sort).toBe('kd');
    expect(DEFAULT_STATE.direction).toBe('desc');
  });

  it('validates sorts, enforces comparison cap, and round-trips query strings', () => {
    const sorts: readonly PlayerDirectorySort[] = PLAYER_SORTS;
    expect(new Set(sorts).size).toBe(PLAYER_SORTS.length);
    for (const sort of PLAYER_SORTS) {
      expect(read(`sort=${sort}`).sort).toBe(sort);
    }
    expect(read('sort=vibes').sort).toBe(DEFAULT_PLAYER_SORT);
    expect(read('dir=sideways').direction).toBe(DEFAULT_PLAYER_DIRECTION);
    expect(read('compare=a,b,c').compare).toEqual(['a', 'b']);
    expect(read('compare=a,,a,%20b%20').compare).toEqual(['a', 'b']);

    const state = read('q=Kael&sort=adr&dir=asc&page=4&compare=a,b&player=a');
    expect(readPlayerDirectory(writePlayerDirectory(state))).toEqual(state);
    expect(writePlayerDirectory(DEFAULT_STATE).toString()).toBe('');
  });

  it('builds IPC queries and reconciles DataTable Set selections in user order', () => {
    expect(toPlayerQuery(DEFAULT_STATE)).toEqual({
      sort: 'kd',
      direction: 'desc',
      page: 1,
      page_size: PLAYER_PAGE_SIZE,
    });
    expect(toPlayerQuery({ ...DEFAULT_STATE, search: 'Kael' })).toMatchObject({ search: 'Kael' });

    expect(reconcileCompare(['a', 'b'], new Set(['b', 'a']))).toEqual(['a', 'b']);
    expect(reconcileCompare(['a'], new Set(['a', 'b']))).toEqual(['a', 'b']);
    expect(reconcileCompare(['a', 'b'], new Set(['b']))).toEqual(['b']);
    expect(reconcileCompare([], new Set(['a', 'b', 'c']))).toHaveLength(PLAYER_COMPARE_LIMIT);
  });
});
