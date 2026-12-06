/*
 * App shell — the persisted shell state (spec §4.2).
 *
 * Shell presentation preferences persist locally
 * and they survive a reload; nothing here ever holds anything a query owns.
 *
 */

import { create } from 'zustand';
import { createJSONStorage, persist } from 'zustand/middleware';

import type { WorkspaceMode } from './navigation';

const MAX_ACKNOWLEDGED_FAILED_IDS = 200;

export interface ShellState {
  /** The current work lens; both modes keep using the same underlying data. */
  mode: WorkspaceMode;
  /** One-time orientation has been completed or explicitly dismissed. */
  onboardingComplete: boolean;
  /** Spec §8 rule 1: 216px text rail → 56px icon rail. */
  navCollapsed: boolean;
  /** Failed activity IDs the user has already seen in ActivityDrawer or /tasks. */
  acknowledgedFailedIds: readonly string[];
  setMode: (mode: WorkspaceMode) => void;
  completeOnboarding: () => void;
  setNavCollapsed: (collapsed: boolean) => void;
  toggleNav: () => void;
  acknowledgeFailedActivities: (ids: readonly string[]) => void;
}

/**
 * The state a fresh install starts from. Exported so a test can restore it
 * without re-typing the defaults — the store is a module singleton and leaks
 * across test files otherwise.
 */
export const SHELL_INITIAL_STATE = {
  mode: 'edit' as const,
  onboardingComplete: false,
  navCollapsed: false,
  acknowledgedFailedIds: [] as readonly string[],
} as const;

export const useShellStore = create<ShellState>()(
  persist(
    (set) => ({
      ...SHELL_INITIAL_STATE,
      setMode: (mode) => set({ mode }),
      completeOnboarding: () => set({ onboardingComplete: true }),
      setNavCollapsed: (navCollapsed) => set({ navCollapsed }),
      toggleNav: () => set((state) => ({ navCollapsed: !state.navCollapsed })),
      acknowledgeFailedActivities: (ids) =>
        set((state) => {
          if (ids.length === 0) return state;
          const existing = new Set(state.acknowledgedFailedIds);
          const additions = ids.filter((id) => !existing.has(id));
          if (additions.length === 0) return state;
          const merged = [...state.acknowledgedFailedIds, ...additions].slice(-MAX_ACKNOWLEDGED_FAILED_IDS);
          return { acknowledgedFailedIds: merged };
        }),
    }),
    {
      name: 'vibe-cs:shell',
      storage: createJSONStorage(() => localStorage),
      partialize: ({ mode, onboardingComplete, navCollapsed, acknowledgedFailedIds }) => ({
        mode,
        onboardingComplete,
        navCollapsed,
        acknowledgedFailedIds,
      }),
    },
  ),
);

/** Puts the store back to `SHELL_INITIAL_STATE`. For tests and nothing else. */
export function resetShellStore(): void {
  useShellStore.setState({ ...SHELL_INITIAL_STATE });
}
