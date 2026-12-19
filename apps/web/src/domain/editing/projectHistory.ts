import type { ProjectChangeGroup } from '../../shared/desktop/dto';

export interface ProjectHistoryCommands {
  readonly undo: ProjectChangeGroup | null;
  readonly redo: ProjectChangeGroup | null;
}

interface HistoryRoot {
  latest: ProjectChangeGroup;
  applied: boolean;
}

/**
 * Reconstruct the linear editor history cursor from immutable Change Groups.
 *
 * A revert is itself a Change Group. Its target can therefore be either an
 * original edit (Undo) or the previous revert in the same chain (Redo). New
 * ordinary edits clear the redo stack, matching desktop editor behavior.
 */
export function projectHistoryCommands(
  changeGroups: readonly ProjectChangeGroup[],
): ProjectHistoryCommands {
  const ordered = [...changeGroups]
    // Interrupted turns retain committed edits and participate in the same history.
    .filter((group) => group.operations.length > 0
      && group.author.kind !== 'system')
    .toSorted((left, right) => left.to_revision - right.to_revision);
  const rootIdByGroupId = new Map<string, string>();
  const roots = new Map<string, HistoryRoot>();
  const undoStack: string[] = [];
  let redoStack: string[] = [];

  const remove = (stack: string[], rootId: string) => {
    const index = stack.lastIndexOf(rootId);
    if (index >= 0) stack.splice(index, 1);
  };

  for (const group of ordered) {
    const targetId = group.reverts_change_group_id;
    if (targetId === null) {
      rootIdByGroupId.set(group.id, group.id);
      roots.set(group.id, { latest: group, applied: true });
      undoStack.push(group.id);
      redoStack = [];
      continue;
    }

    const rootId = rootIdByGroupId.get(targetId);
    if (rootId === undefined) continue;
    const root = roots.get(rootId);
    if (root === undefined) continue;
    rootIdByGroupId.set(group.id, rootId);
    root.latest = group;
    if (root.applied) {
      root.applied = false;
      remove(undoStack, rootId);
      redoStack.push(rootId);
    } else {
      root.applied = true;
      remove(redoStack, rootId);
      undoStack.push(rootId);
    }
  }

  const undoRoot = roots.get(undoStack.at(-1) ?? '');
  const redoRoot = roots.get(redoStack.at(-1) ?? '');
  return {
    undo: undoRoot?.latest ?? null,
    redo: redoRoot?.latest ?? null,
  };
}

/**
 * Returns IDs of root Change Groups whose edits are currently active (not reverted).
 */
export function activeAppliedChangeGroupIds(
  changeGroups: readonly ProjectChangeGroup[],
): ReadonlySet<string> {
  const ordered = [...changeGroups]
    .filter((group) => group.operations.length > 0 && group.author.kind !== 'system')
    .toSorted((left, right) => left.to_revision - right.to_revision);
  const rootIdByGroupId = new Map<string, string>();
  const roots = new Map<string, HistoryRoot>();

  for (const group of ordered) {
    const targetId = group.reverts_change_group_id;
    if (targetId === null) {
      rootIdByGroupId.set(group.id, group.id);
      roots.set(group.id, { latest: group, applied: true });
      continue;
    }
    const rootId = rootIdByGroupId.get(targetId);
    if (rootId === undefined) continue;
    const root = roots.get(rootId);
    if (root === undefined) continue;
    rootIdByGroupId.set(group.id, rootId);
    root.latest = group;
    root.applied = !root.applied;
  }

  const applied = new Set<string>();
  for (const [rootId, root] of roots) {
    if (root.applied) applied.add(rootId);
  }
  const revertedTargets = new Set(
    changeGroups
      .map((group) => group.reverts_change_group_id)
      .filter((id): id is string => id !== null),
  );
  for (const group of changeGroups) {
    if (group.operations.length === 0 && group.reverts_change_group_id === null && !revertedTargets.has(group.id)) {
      applied.add(group.id);
    }
  }
  return applied;
}

export function latestActiveAgentChangeGroup(
  changeGroups: readonly ProjectChangeGroup[],
): ProjectChangeGroup | null {
  const appliedGroupIds = activeAppliedChangeGroupIds(changeGroups);
  return changeGroups.find((group) =>
    group.author.kind === 'agent' && appliedGroupIds.has(group.id)) ?? null;
}
