//! Shared HTTP authorization, before native routing or session forwarding.
use super::Role;

/// Top-level SPA category router paths (served with the HTML shell alongside `/`).
pub const SPA_CATEGORY_PATHS: &[&str] = &["/project", "/agent", "/ontology", "/admin"];

/// True for `/` or any top-level SPA category path (with or without trailing `/`).
pub fn is_spa_shell_path(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let normalized = path.trim_end_matches('/');
    SPA_CATEGORY_PATHS.contains(&normalized)
}

fn family(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub fn read_operation(method: &str, path: &str) -> bool {
    matches!(method, "GET" | "HEAD")
        || method == "POST"
            && (path == "/api/brain/search"
                || path == "/api/todo/context-preview"
                || path == "/api/todo/validate-files"
                || path == "/api/project/ontology-conflicts/check"
                || path.starts_with("/api/ontology/") && path.ends_with("/vector-search"))
}

pub fn allowed(role: Role, method: &str, path: &str) -> bool {
    if role == Role::Admin {
        return true;
    }
    if is_spa_shell_path(path) || path == "/favicon.ico" || path.starts_with("/static/") {
        return matches!(method, "GET" | "HEAD");
    }
    if [
        "/api/users",
        "/api/tokens",
        "/api/admin",
        "/api/config",
        "/api/metrics",
        "/metrics",
    ]
    .iter()
    .any(|root| family(path, root))
    {
        return false;
    }
    // Platform pages need node/operator choices, not maintenance or operator admin writes.
    if family(path, "/api/operators") {
        return matches!(method, "GET" | "HEAD");
    }
    if family(path, "/api/nodes") {
        let parts: Vec<_> = path.trim_matches('/').split('/').collect();
        let is_operator_read = matches!(method, "GET" | "HEAD")
            && ((parts.len() == 4 && parts[3] == "operators")
                || (parts.len() == 5 && parts[3] == "operators")
                || (parts.len() == 6 && parts[3] == "operators" && parts[5] == "status"));
        return is_operator_read
            || matches!(method, "GET" | "HEAD")
                && (path == "/api/nodes"
                    || parts.len() == 4
                        && matches!(parts[3], "dialogs" | "execution-capabilities"))
            || role == Role::Editor
                && parts.len() == 4
                && parts[3] == "dialogs"
                && method == "DELETE";
    }
    if matches!(
        path,
        "/api/me" | "/api/time" | "/api/health" | "/api/ready" | "/api/tui/agent-capabilities"
    ) {
        return matches!(method, "GET" | "HEAD");
    }
    // Resource transitions are issued by the execution runtime after cleanup.
    // Editors may cancel an execution, but cannot assert that its processes stopped.
    if path.starts_with("/api/executions/") && path.ends_with("/resources") {
        return matches!(method, "GET" | "HEAD");
    }
    // Fleet-wide NFSv3 export lifecycle controls are infrastructure
    // administration: non-admin roles may inspect status but cannot start/stop
    // exports shared by every node.
    if [
        "/api/agents/nfs",
        "/api/dag/binaries/nfs",
        "/api/dag/workspace/nfs",
        "/api/ontology/nfs",
        "/api/project/todos/nfs",
    ]
    .iter()
    .any(|root| family(path, root))
    {
        return matches!(method, "GET" | "HEAD");
    }
    // Workspace browser is strictly read-only across every non-admin role.
    if family(path, "/api/workspace") {
        return matches!(method, "GET" | "HEAD");
    }
    let platform = [
        "/api/project",
        "/api/executions",
        "/api/sessions",
        "/api/agents",
        "/api/brain",
        "/api/dag",
        "/api/todo",
        "/api/teams",
        "/api/schedules",
        "/api/ontology",
        "/api/harnesses",
        "/api/models",
        "/api/skills",
    ]
    .iter()
    .any(|root| family(path, root));
    platform && (role == Role::Editor || read_operation(method, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_cover_platform_but_protect_administration() {
        for role in [Role::Viewer, Role::Editor] {
            for path in [
                "/api/users",
                "/api/tokens/x",
                "/api/admin/release",
                "/api/nodes/channel",
                "/api/nodes/n/maintenance",
            ] {
                assert!(!allowed(role, "GET", path), "{role:?} {path}");
                assert!(!allowed(role, "POST", path));
                assert!(allowed(Role::Admin, "POST", path));
            }
            assert!(allowed(role, "GET", "/api/nodes"));
            assert!(allowed(role, "GET", "/api/nodes/n/dialogs"));
        }
        for path in [
            "/api/project/todos/t",
            "/api/agents/a",
            "/api/ontology/envs/debug/entities",
            "/api/sessions/s/prompt",
            "/api/executions/x/commands",
            "/api/harnesses/codex",
        ] {
            assert!(allowed(Role::Viewer, "GET", path));
            for method in ["POST", "PUT", "PATCH", "DELETE"] {
                assert!(!allowed(Role::Viewer, method, path));
                assert!(allowed(Role::Editor, method, path));
            }
        }
        assert!(allowed(
            Role::Viewer,
            "POST",
            "/api/ontology/envs/debug/vector-search"
        ));
        assert!(!allowed(Role::Viewer, "POST", "/api/me"));
        assert!(!allowed(Role::Editor, "GET", "/api/unregistered"));
    }

    #[test]
    fn resource_ownership_writes_require_administration() {
        for role in [Role::Viewer, Role::Editor] {
            assert!(allowed(role, "GET", "/api/executions/run/resources"));
            assert!(!allowed(role, "POST", "/api/executions/run/resources"));
            assert!(!allowed(role, "GET", "/api/resource-admission-provider"));
            assert!(!allowed(role, "PUT", "/api/resource-admission-provider"));
        }
        assert!(allowed(
            Role::Admin,
            "POST",
            "/api/executions/run/resources"
        ));
        assert!(allowed(
            Role::Admin,
            "PUT",
            "/api/resource-admission-provider"
        ));
    }

    #[test]
    fn nfs_export_mutations_require_administration() {
        for path in [
            "/api/agents/nfs",
            "/api/dag/binaries/nfs",
            "/api/dag/workspace/nfs",
            "/api/ontology/nfs",
            "/api/project/todos/nfs",
        ] {
            for role in [Role::Viewer, Role::Editor] {
                assert!(allowed(role, "GET", path), "{role:?} GET {path}");
                for method in ["POST", "PUT", "PATCH", "DELETE"] {
                    assert!(!allowed(role, method, path), "{role:?} {method} {path}");
                }
            }
            assert!(allowed(Role::Admin, "POST", path), "Admin POST {path}");
        }
    }

    #[test]
    fn workspace_routes_are_read_only_for_non_admins() {
        for path in ["/api/workspace/files", "/api/workspace/file"] {
            for role in [Role::Viewer, Role::Editor] {
                assert!(allowed(role, "GET", path), "{role:?} GET {path}");
                for method in ["POST", "PUT", "PATCH", "DELETE"] {
                    assert!(!allowed(role, method, path), "{role:?} {method} {path}");
                }
            }
            assert!(allowed(Role::Admin, "GET", path));
        }
    }

    #[test]
    fn spa_category_paths_allow_get_head_only_for_non_admins() {
        for path in [
            "/",
            "/project",
            "/project/",
            "/agent",
            "/agent/",
            "/ontology",
            "/ontology/",
            "/admin",
            "/admin/",
        ] {
            assert!(is_spa_shell_path(path), "expected SPA shell path: {path}");
            for role in [Role::Viewer, Role::Editor] {
                assert!(allowed(role, "GET", path), "{role:?} GET {path}");
                assert!(allowed(role, "HEAD", path), "{role:?} HEAD {path}");
                assert!(!allowed(role, "POST", path), "{role:?} POST {path}");
            }
        }
        assert!(!is_spa_shell_path("/api/project"));
        assert!(!is_spa_shell_path("/project/extra"));
        assert!(!is_spa_shell_path("/admin/users"));
    }

    #[test]
    fn operator_mutations_require_admin_while_reads_are_open() {
        for role in [Role::Viewer, Role::Editor] {
            assert!(allowed(role, "GET", "/api/operators"));
            assert!(allowed(role, "GET", "/api/nodes/n1/operators"));
            assert!(allowed(role, "GET", "/api/nodes/n1/operators/op-1"));
            assert!(allowed(role, "GET", "/api/nodes/n1/operators/op-1/status"));
            assert!(!allowed(role, "POST", "/api/nodes/n1/operators"));
            assert!(!allowed(role, "PATCH", "/api/nodes/n1/operators/op-1"));
            assert!(!allowed(role, "DELETE", "/api/nodes/n1/operators/op-1"));
        }
        assert!(allowed(Role::Admin, "POST", "/api/nodes/n1/operators"));
        assert!(allowed(
            Role::Admin,
            "PATCH",
            "/api/nodes/n1/operators/op-1"
        ));
        assert!(allowed(
            Role::Admin,
            "DELETE",
            "/api/nodes/n1/operators/op-1"
        ));
    }

    #[test]
    fn project_ontology_conflicts_preflight_is_readable_by_viewer_while_writes_require_editor() {
        assert!(allowed(
            Role::Viewer,
            "GET",
            "/api/project/goals/g1/ontology-changes"
        ));
        assert!(allowed(
            Role::Viewer,
            "GET",
            "/api/project/initiatives/i1/ontology-changes"
        ));
        assert!(allowed(
            Role::Viewer,
            "GET",
            "/api/project/ontology-conflicts"
        ));
        assert!(allowed(
            Role::Viewer,
            "POST",
            "/api/project/ontology-conflicts/check"
        ));
        assert!(!allowed(
            Role::Viewer,
            "POST",
            "/api/project/goals/g1/ontology-changes"
        ));
        assert!(!allowed(
            Role::Viewer,
            "DELETE",
            "/api/project/goals/g1/ontology-changes/c1"
        ));
        assert!(allowed(
            Role::Editor,
            "POST",
            "/api/project/goals/g1/ontology-changes"
        ));
        assert!(allowed(
            Role::Editor,
            "DELETE",
            "/api/project/initiatives/i1/ontology-changes/c1"
        ));
        assert!(!allowed(
            Role::Viewer,
            "PUT",
            "/api/project/goals/g1/ontology-status"
        ));
        assert!(!allowed(
            Role::Viewer,
            "PUT",
            "/api/project/initiatives/i1/ontology-status"
        ));
        assert!(allowed(
            Role::Editor,
            "PUT",
            "/api/project/goals/g1/ontology-status"
        ));
        assert!(allowed(
            Role::Editor,
            "PUT",
            "/api/project/initiatives/i1/ontology-status"
        ));
    }
}
