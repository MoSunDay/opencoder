import { useStore } from "../store.js";
import { PageShell } from "../shell/pageShell.jsx";
import { EnvContext, SERVER_ENV } from "./env";
import GraphPage from "./pages/graph/GraphPage";
import "./styles.css";

export function OntologyGraphPanel() {
  const { identity } = useStore();
  const context = { env: SERVER_ENV, canManage: ["admin", "editor"].includes(identity?.role ?? "") };
  return (
    <PageShell page="ontologyGraph">
      <EnvContext.Provider value={context}>
        <GraphPage />
      </EnvContext.Provider>
    </PageShell>
  );
}
