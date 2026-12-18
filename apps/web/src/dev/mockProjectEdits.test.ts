import { expect, it } from 'vitest';

import { projectHistoryCommands } from '../domain/editing/projectHistory';
import { applyMockPatch, mockChangeGroups, mockProject, revertMockChangeGroup } from './mockProjectEdits';

it('keeps browser edits undoable and redoable through the workspace history', () => {
  const original = mockProject();
  const [first] = original.document.tracks;
  if (!first) throw new Error('Expected a Story track');
  const edit = applyMockPatch({
    project_id: original.id, base_revision: original.revision, scope: { kind: 'project' },
    author: { kind: 'human' }, reverts_change_group_id: null, summary: 'Trim story',
    operations: [{ op: 'replace_track_clips', track_id: first.id, clips: first.clips.slice(0, -1) }],
  });
  expect(projectHistoryCommands(mockChangeGroups()).undo).toEqual(edit.change_group);
  const undo = revertMockChangeGroup(edit.change_group.id, edit.project.revision);
  expect(undo.project.document.tracks).toEqual(original.document.tracks);
  expect(projectHistoryCommands(mockChangeGroups()).redo).toEqual(undo.change_group);
  const redo = revertMockChangeGroup(undo.change_group.id, undo.project.revision);
  expect(redo.project.document).toEqual(edit.project.document);
  expect(projectHistoryCommands(mockChangeGroups()).undo).toEqual(redo.change_group);
});
