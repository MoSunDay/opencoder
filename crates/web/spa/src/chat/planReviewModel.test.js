import { describe, expect, it } from 'vitest';
import {
  extractPlanText,
  extractToolChanges,
  insertFilePathToken,
  planClearActionState,
  workspaceFileEndpoint,
} from './planReviewModel.js';

describe('planReviewModel', () => {
  it('extracts the latest non-empty assistant text turn as plan text', () => {
    const turns = [
      { kind: 'text', role: 'user', text: 'make a plan' },
      { kind: 'text', role: 'assistant', text: '# Plan v1' },
      { kind: 'text', role: 'user', text: 'refine it' },
      { kind: 'text', role: 'assistant', text: '## Plan v2\n- step A' },
      { kind: 'text', role: 'assistant', text: '   ' },
    ];
    expect(extractPlanText(turns)).toBe('## Plan v2\n- step A');
    expect(extractPlanText([])).toBe('');
  });

  it('aggregates file-modifying tool calls from steps and standalone tool turns', () => {
    const turns = [
      {
        kind: 'steps',
        calls: [
          { kind: 'tool', name: 'read_file', input: JSON.stringify({ path: 'README.md' }), output: 'ok' },
          { kind: 'tool', name: 'edit_file', input: JSON.stringify({ path: './src/a.rs' }), output: 'updated 2 lines', isError: false },
          { kind: 'tool', name: 'write_file', input: JSON.stringify({ file_path: 'src/a.rs' }), output: 'wrote file', isError: true },
          {
            kind: 'tool',
            name: 'apply_patch',
            input: '*** Begin Patch\n*** Update File: crates/web/src/lib.rs\n*** Add File: crates/web/src/api_workspace.rs\n*** End Patch',
            output: 'patched',
          },
        ],
      },
      { kind: 'tool', name: 'delete_file', input: JSON.stringify({ path: 'old.tmp' }), output: 'deleted' },
    ];
    expect(extractToolChanges(turns)).toEqual([
      { path: 'crates/web/src/api_workspace.rs', actions: ['apply_patch'], count: 1, hasError: false, latestSummary: 'patched' },
      { path: 'crates/web/src/lib.rs', actions: ['apply_patch'], count: 1, hasError: false, latestSummary: 'patched' },
      { path: 'old.tmp', actions: ['delete_file'], count: 1, hasError: false, latestSummary: 'deleted' },
      { path: 'src/a.rs', actions: ['edit_file', 'write_file'], count: 2, hasError: true, latestSummary: 'wrote file' },
    ]);
  });

  it('computes plan clear action availability cleanly across roles and states', () => {
    expect(planClearActionState({ sessionAgent: 'plan', busy: false, liveSubagents: 0, hasSession: true, canEdit: true }))
      .toEqual({ allowed: true, reason: '' });
    expect(planClearActionState({ sessionAgent: 'act', busy: false, liveSubagents: 0, hasSession: true, canEdit: true }).allowed)
      .toBe(false);
    expect(planClearActionState({ sessionAgent: 'plan', busy: true, liveSubagents: 0, hasSession: true, canEdit: true }).allowed)
      .toBe(false);
    expect(planClearActionState({ sessionAgent: 'plan', busy: false, liveSubagents: 0, hasSession: true, canEdit: false }).allowed)
      .toBe(false);
  });

  it('inserts normalized file paths and encodes endpoint query params', () => {
    expect(insertFilePathToken('', './src/main.rs')).toBe('src/main.rs ');
    expect(insertFilePathToken('check', 'src/main.rs')).toBe('check src/main.rs ');
    expect(workspaceFileEndpoint('n1', 'src/a b.rs')).toBe('/api/workspace/file?node_id=n1&path=src%2Fa+b.rs');
  });
});
