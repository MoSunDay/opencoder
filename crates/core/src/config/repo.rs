//! Repo-scoped config discovery.
//!
//! The repo root is the nearest ancestor of the working directory that owns a
//! `.git` entry (a directory for plain clones, a file for worktrees and
//! submodules); without one the working directory is its own root. Project
//! config candidates then span the working directory first and the repo root
//! second, so a sub-directory keeps shadowing the repo while the repo still
//! shadows the user-global files.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

/// Project config files relative to a project directory, highest priority first.
const PROJECT_FILES: [&str; 2] = [".opencoder/config.json", "opencoder.json"];

/// Nearest ancestor of `workdir` containing a `.git` entry (directory or
/// file), else `workdir` itself. Pure path walk: nothing is canonicalized.
pub fn repo_root(workdir: &Path) -> PathBuf {
    workdir
        .ancestors()
        .take_while(|dir| !dir.as_os_str().is_empty())
        .find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workdir.to_path_buf())
}

/// Project config candidates, most specific first: the working directory's
/// `.opencoder/config.json` and `opencoder.json`, then the same two under the
/// repo root (omitted when they repeat the working directory's own).
pub fn project_config_paths(workdir: &Path) -> Vec<PathBuf> {
    let root = repo_root(workdir);
    let mut paths = Vec::with_capacity(4);
    for dir in [workdir, root.as_path()] {
        for file in PROJECT_FILES {
            let path = dir.join(file);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// Repo-level Env selection read from `project.env` in the project files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RepoEnvSelection {
    /// No project file carries `project.env`.
    Unset,
    /// `null` or an empty string: Env selection is explicitly off.
    Off,
    /// An Env name.
    Name(String),
}

fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// First `project.env` found in [`project_config_paths`] order. Unreadable or
/// corrupt files are skipped with a warning; a file that has `project` but no
/// `env` key does not stop the scan. A non-string, non-null value is an error.
pub(crate) fn repo_env_selection(workdir: &Path) -> Result<RepoEnvSelection> {
    for path in project_config_paths(workdir) {
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(
                    "skipping unreadable project config {}: {error}",
                    path.display()
                );
                continue;
            }
        };
        let value: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(
                    "skipping corrupt project config {}: {error}",
                    path.display()
                );
                continue;
            }
        };
        let Some(env) = value.get("project").and_then(|project| project.get("env")) else {
            continue;
        };
        return match env {
            serde_json::Value::Null => Ok(RepoEnvSelection::Off),
            serde_json::Value::String(name) if name.trim().is_empty() => Ok(RepoEnvSelection::Off),
            serde_json::Value::String(name) => Ok(RepoEnvSelection::Name(name.clone())),
            other => Err(CoreError::Config(format!(
                "project.env in {} must be an Env name or null, got {}",
                path.display(),
                json_kind(other)
            ))),
        };
    }
    Ok(RepoEnvSelection::Unset)
}

#[cfg(test)]
mod tests {
    use super::{project_config_paths, repo_env_selection, repo_root, RepoEnvSelection};
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    fn write_json(path: &Path, value: Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value.to_string()).unwrap();
    }

    fn git_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        dir
    }

    #[test]
    fn repo_root_finds_git_directory_from_a_nested_workdir() {
        let repo = git_repo();
        let nested = repo.path().join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(repo_root(&nested), repo.path());
        assert_eq!(repo_root(repo.path()), repo.path());
    }

    #[test]
    fn repo_root_accepts_a_git_file_and_ignores_non_git_ancestors() {
        let outer = tempfile::tempdir().unwrap();
        let worktree = outer.path().join("worktree");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            "gitdir: /elsewhere/main/.git/worktrees/worktree\n",
        )
        .unwrap();
        assert_eq!(repo_root(&worktree), worktree);
        let plain = outer.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            repo_root(&plain),
            plain,
            "no .git anywhere: workdir is the root"
        );
    }

    #[test]
    fn nested_repo_root_wins_over_the_outer_repo() {
        let outer = git_repo();
        let inner = outer.path().join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join(".git"), "gitdir: /elsewhere/inner\n").unwrap();
        let nested = inner.join("src");
        assert_eq!(repo_root(&nested), inner);
        assert_eq!(repo_root(&outer.path().join("src")), outer.path());
    }

    #[test]
    fn project_config_paths_list_workdir_then_repo_root_without_duplicates() {
        let repo = git_repo();
        let nested = repo.path().join("pkg");
        assert_eq!(
            project_config_paths(&nested),
            [
                nested.join(".opencoder/config.json"),
                nested.join("opencoder.json"),
                repo.path().join(".opencoder/config.json"),
                repo.path().join("opencoder.json"),
            ]
        );
        assert_eq!(
            project_config_paths(repo.path()),
            [
                repo.path().join(".opencoder/config.json"),
                repo.path().join("opencoder.json"),
            ]
        );
    }

    #[test]
    fn repo_env_selection_reads_the_most_specific_project_env() {
        let repo = git_repo();
        let nested = repo.path().join("pkg");
        assert_eq!(
            repo_env_selection(&nested).unwrap(),
            RepoEnvSelection::Unset
        );
        write_json(
            &repo.path().join("opencoder.json"),
            json!({"project": {"env": "shared"}}),
        );
        assert_eq!(
            repo_env_selection(&nested).unwrap(),
            RepoEnvSelection::Name("shared".into())
        );
        // A `project` block without `env` does not stop the scan.
        write_json(
            &nested.join(".opencoder/config.json"),
            json!({"project": {"todo_storage": {"max_file_bytes": 1}}}),
        );
        assert_eq!(
            repo_env_selection(&nested).unwrap(),
            RepoEnvSelection::Name("shared".into())
        );
        write_json(
            &nested.join("opencoder.json"),
            json!({"project": {"env": "local"}}),
        );
        assert_eq!(
            repo_env_selection(&nested).unwrap(),
            RepoEnvSelection::Name("local".into())
        );
    }

    #[test]
    fn repo_env_selection_treats_null_and_blank_as_off_and_skips_bad_files() {
        let repo = git_repo();
        std::fs::write(repo.path().join("opencoder.json"), "{not json").unwrap();
        write_json(
            &repo.path().join(".opencoder/config.json"),
            json!({"project": {"env": "  "}}),
        );
        assert_eq!(
            repo_env_selection(repo.path()).unwrap(),
            RepoEnvSelection::Off,
            "the corrupt legacy file is skipped, the blank string means off"
        );
        write_json(
            &repo.path().join(".opencoder/config.json"),
            json!({"project": {"env": null}}),
        );
        assert_eq!(
            repo_env_selection(repo.path()).unwrap(),
            RepoEnvSelection::Off
        );
    }

    #[test]
    fn repo_env_selection_rejects_non_string_values() {
        let repo = git_repo();
        for bad in [
            json!({"project": {"env": 3}}),
            json!({"project": {"env": ["a"]}}),
        ] {
            write_json(&repo.path().join("opencoder.json"), bad);
            let error = repo_env_selection(repo.path()).unwrap_err().to_string();
            assert!(error.contains("project.env"), "{error}");
        }
    }

    #[test]
    fn relative_and_missing_workdirs_fall_back_to_the_workdir() {
        assert_eq!(
            repo_root(Path::new("relative/child")),
            PathBuf::from("relative/child")
        );
        // A workdir that does not exist (yet) still resolves its ancestors.
        let base = tempfile::tempdir().unwrap();
        let missing = base.path().join("missing/child");
        assert_eq!(repo_root(&missing), missing);
        assert_eq!(project_config_paths(&missing).len(), 2);
    }
}
