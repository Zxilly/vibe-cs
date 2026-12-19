import { create } from 'zustand';
import { createJSONStorage, persist } from 'zustand/middleware';

import type { AgentCursorSummary } from '../editing/agentPanel/types';

export interface AgentStoreState {
  drawerOpen: boolean;
  pendingPrompt: string | null;
  globalSessionId: string | null;
  followAgent: boolean;
  agentCursor: AgentCursorSummary | null;
  openAgentDrawer: (prompt?: string) => void;
  closeAgentDrawer: () => void;
  consumePendingPrompt: () => string | null;
  setGlobalSessionId: (sessionId: string | null) => void;
  setFollowAgent: (followAgent: boolean) => void;
  toggleFollowAgent: () => void;
  setAgentCursor: (cursor: AgentCursorSummary | null) => void;
}

export const AGENT_STORE_INITIAL_STATE = {
  drawerOpen: false,
  pendingPrompt: null as string | null,
  globalSessionId: null as string | null,
  followAgent: true,
  agentCursor: null as AgentCursorSummary | null,
} as const;

export const useAgentStore = create<AgentStoreState>()(
  persist(
    (set, get) => ({
      ...AGENT_STORE_INITIAL_STATE,
      openAgentDrawer: (prompt) => {
        const trimmed = prompt?.trim() ?? '';
        set({
          drawerOpen: true,
          ...(trimmed === '' ? {} : { pendingPrompt: trimmed }),
        });
      },
      closeAgentDrawer: () => set({ drawerOpen: false }),
      consumePendingPrompt: () => {
        const current = get().pendingPrompt;
        if (current !== null) {
          set({ pendingPrompt: null });
        }
        return current;
      },
      setGlobalSessionId: (globalSessionId) => set({ globalSessionId }),
      setFollowAgent: (followAgent) => set({ followAgent }),
      toggleFollowAgent: () => set((state) => ({ followAgent: !state.followAgent })),
      setAgentCursor: (agentCursor) => set({ agentCursor }),
    }),
    {
      name: 'vibe-cs:agent-copilot',
      storage: createJSONStorage(() => localStorage),
      partialize: ({ globalSessionId, followAgent }) => ({
        globalSessionId,
        followAgent,
      }),
    },
  ),
);

export function resetAgentStore(): void {
  useAgentStore.setState({ ...AGENT_STORE_INITIAL_STATE });
}
