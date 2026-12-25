// panels.jsx — store `page` → lazy-loaded panel component map. Heavy pages
// (Ontology Graph / DAG / Brain / Editor / Project / Chat / Admin) load on
// demand as deterministic Vite chunks embedded inside the Rust binary.

import { Spin } from 'antd';
import { lazy, Suspense } from 'react';

function lazyPanel(loader, exportName) {
  const LazyComponent = lazy(() =>
    loader().then((mod) => ({ default: exportName ? mod[exportName] : mod.default })),
  );
  return function LazyPanel(props) {
    return (
      <Suspense fallback={<div className="fleet-panel-loading"><Spin /></div>}>
        <LazyComponent {...props} />
      </Suspense>
    );
  };
}

/// Page components keyed by store `page`. Keys must equal nav.js ALL_PAGES
/// exactly (asserted by shell/headerContract.dom.test.jsx).
export const PANELS = {
  users: lazyPanel(() => import('../admin/users.jsx'), 'UsersPanel'),
  operators: lazyPanel(() => import('../admin/operators/panel.jsx'), 'OperatorsPanel'),
  chat: lazyPanel(() => import('../chat.jsx'), 'ChatPanel'),
  team: lazyPanel(() => import('../fleet/teams.jsx'), 'FleetTeamsPanel'),
  topics: lazyPanel(() => import('../fleet/executions.jsx'), 'ExecutionsPanel'),
  schedules: lazyPanel(() => import('../schedule/panel.jsx'), 'SchedulePanel'),
  project: lazyPanel(() => import('../project/project.jsx'), 'ProjectPanel'),
  projectTags: lazyPanel(() => import('../project/tags/panel.jsx'), 'ProjectTagsPanel'),
  dag: lazyPanel(() => import('../dagPanel.jsx'), 'DagPanel'),
  todos: lazyPanel(() => import('../todoPanel.jsx'), 'TodoPanel'),
  agents: lazyPanel(() => import('../agentsConfig.jsx'), 'AgentsPanel'),
  nodes: lazyPanel(() => import('../fleet/nodes.jsx'), 'FleetNodesPanel'),
  brain: lazyPanel(() => import('../fleet/brain.jsx'), 'FleetBrainPanel'),
  ontologyGraph: lazyPanel(() => import('../ontology/graphPanel.tsx'), 'OntologyGraphPanel'),
  ontologyEntities: lazyPanel(() => import('../ontology/panels.tsx'), 'OntologyEntitiesPanel'),
  ontologyTypes: lazyPanel(() => import('../ontology/panels.tsx'), 'OntologyTypesPanel'),
  ontologyRelationships: lazyPanel(() => import('../ontology/panels.tsx'), 'OntologyRelationshipsPanel'),
  ontologyFreshness: lazyPanel(() => import('../ontology/panels.tsx'), 'OntologyFreshnessPanel'),
};
