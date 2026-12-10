const STAGED_WRITE_BYTE_THRESHOLD = 8000;
const STAGED_WRITE_LINE_THRESHOLD = 180;
function workspaceWriteGuidance() {
  return {
    defaultMode: 'shape-based',
    modes: {
      'exact-replace': {
        tool: 'relai_edit',
        when: [
          'localized edits inside existing files',
          'large source files when only a small region changes',
          'template-heavy or interpolation-heavy files',
          'duplicate import cleanup, lint-only text edits, and focused behavior changes'
        ]
      },
      'direct-write': {
        tool: 'relai_edit',
        when: ['complete replacement of one file; Rel.AI stages large content internally when needed']
      },
      'apply-update': {
        tool: 'relai_edit',
        when: [
          'a multi-file change is already represented as a unified patch (pass updateText)',
          'several related files need coordinated text edits (pass edits: [...])'
        ]
      },
      'workspace-tidy': {
        tools: ['relai_changes'],
        when: ['generated session artifacts should be tidied through a bounded plan']
      }
    },
    selectionOrder: [
      'Use exact-replace for localized edits inside existing files.',
      'Use direct-write for complete replacement of one file regardless of size.',
      'Use apply-update when the change is naturally patch-shaped across files.',
      'Use workspace-tidy plan/run for generated session artifacts.'
    ],
    examples: {
      exactReplace: 'relai_edit { workspace, path, expectedSha256?, oldText, newText, occurrence?, work_id? }',
      directWrite: 'relai_edit { workspace, path, expectedSha256?, content, work_id? }',
      applyUpdate: 'relai_edit { workspace, updateText, returnDiff: true, work_id? }',
      workspaceTidyPlan: "relai_changes { action: 'tidy_plan', work_id, mode: 'session_untracked' }",
      workspaceTidyRun: "relai_changes { action: 'tidy_run', work_id, planId }"
    },
    next: 'Choose the edit shape by the intended change. Rel.AI handles large complete-file writes internally; runChecks remains explicit.'
  };
}

export { STAGED_WRITE_BYTE_THRESHOLD, STAGED_WRITE_LINE_THRESHOLD, workspaceWriteGuidance };
