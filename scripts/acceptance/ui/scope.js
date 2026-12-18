const MOBILE_VIEWPORTS = ['375x667', '390x844', '412x915', '390x460', '844x390', '768x900', '1280x800'];

const CASES = [
  { name: 'platform', script: 'platform.js', native: true, pages: ['nodes', 'users', 'topics', 'schedules', 'dag', 'team', 'chat', 'agents'] },
  { name: 'chat-transcript', script: 'conversations/transcript.js', pages: ['chat'] },
  { name: 'chat-gates', script: 'conversations/gates.js', pages: ['chat'] },
  { name: 'chat-bg-shell', script: 'conversations/bg_shell.js', pages: ['chat'] },
  { name: 'chat-attachments', script: 'conversations/attachments.js', pages: ['chat'] },
  {
    name: 'chat-mobile',
    script: 'conversations/mobile.js',
    modules: [
      'conversations/mobile/viewportMatrix.js',
      'conversations/mobile/composerFlows.js',
      'conversations/mobile/interactiveFlows.js',
    ],
    viewports: MOBILE_VIEWPORTS,
    pages: ['chat'],
  },
  { name: 'project', script: 'project/main.js', args: ['--workbench-only'], pages: ['project'] },
  { name: 'project-capabilities', script: 'project/capabilities/main.js', native: true, pages: ['project', 'chat', 'dag', 'brain', 'topics'] },
  { name: 'project-board', script: 'project_workbench_ui.js', pages: ['project', 'projectTags'] },
  { name: 'dag-results', script: 'dag_results.js', native: true, pages: ['dag', 'topics'] },
  { name: 'dag-dynamic', script: 'dag_dynamic.js', native: true, pages: ['dag'] },
  { name: 'todo', script: 'todo_workbench/main.js', pages: ['todos', 'topics'] },
  { name: 'todo-initialization', script: 'todo_initialization_ui.js', pages: ['todos'] },
  { name: 'brain', cargo: true, pages: ['brain', 'topics'] },
  { name: 'brain-editor', script: 'brain/ui/editor.js', pages: ['brain'] },
  { name: 'ontology', python: 'ontology/main.py', pages: ['ontologyGraph', 'ontologyEntities', 'ontologyTypes', 'ontologyRelationships'] },
  { name: 'tui', terminal: true, pages: [] },
];

function verifyCoverage(pages, cases = CASES) {
  const names = cases.map((item) => item.name);
  if (new Set(names).size !== names.length) throw new Error('duplicate acceptance case');
  const covered = new Set(cases.flatMap((item) => item.pages));
  const missing = pages.filter((page) => !covered.has(page));
  const unknown = [...covered].filter((page) => !pages.includes(page));
  if (missing.length || unknown.length) throw new Error(`UI coverage mismatch: missing=${missing.join(',')} unknown=${unknown.join(',')}`);
  return Object.fromEntries(pages.map((page) => [page, cases.filter((item) => item.pages.includes(page)).map((item) => item.name)]));
}

module.exports = { CASES, MOBILE_VIEWPORTS, verifyCoverage };
