//! Repo-scoped config: repo-root discovery, read priority
//! (workdir > repo root > global), Auto/Project save routing into repo scope
//! (never global), and domain-file copy-on-write. The repo-level Env selection
//! lives in `config_repo_env.rs`.

use std::path::{Path, PathBuf};

use opencoder_core::config::project_config_paths;
use opencoder_core::{create_config_env, repo_root, scoped_config_home, Config, ConfigSaveRoute};

fn write_json(path: &Path, value: serde_json::Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, value.to_string()).unwrap();
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// A repo with a `.git` directory plus a nested working directory `pkg/src`.
fn repo_with_workdir() -> (tempfile::TempDir, PathBuf) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let work = repo.path().join("pkg/src");
    std::fs::create_dir_all(&work).unwrap();
    (repo, work)
}

fn cli(label: &str) -> serde_json::Value {
    serde_json::json!({format!("{label}-cli"): {"enabled": true, "content": label}})
}

#[test]
fn repo_root_is_the_nearest_git_ancestor_and_fallback_is_the_workdir() {
    let (repo, work) = repo_with_workdir();
    assert_eq!(repo_root(&work), repo.path());
    assert_eq!(
        project_config_paths(&work),
        [
            work.join(".opencoder/config.json"),
            work.join("opencoder.json"),
            repo.path().join(".opencoder/config.json"),
            repo.path().join("opencoder.json"),
        ]
    );
    // A nested repo (`.git` file, as in a worktree) is its own root.
    let inner = repo.path().join("pkg/vendor");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join(".git"), "gitdir: /elsewhere/vendor\n").unwrap();
    assert_eq!(repo_root(&inner.join("lib")), inner);
    // Without any `.git` the workdir is its own root.
    let plain = tempfile::tempdir().unwrap();
    let deep = plain.path().join("deep");
    assert_eq!(repo_root(&deep), deep);
    assert_eq!(project_config_paths(&deep).len(), 2);
}

#[test]
fn read_priority_is_workdir_then_repo_root_then_global() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let global = home.path().join(".opencoder/config.json");
    let repo_file = repo.path().join("opencoder.json");
    let repo_hidden = repo.path().join(".opencoder/config.json");
    let work_file = work.join("opencoder.json");
    write_json(
        &global,
        serde_json::json!({"model": "global/model", "fps": 30}),
    );
    write_json(&repo_file, serde_json::json!({"model": "repo/model"}));
    let loaded = Config::load(&work).unwrap();
    assert_eq!(loaded.model, "repo/model", "repo root beats global");
    assert_eq!(loaded.fps, Some(30), "global keys still merge through");
    write_json(&work_file, serde_json::json!({"model": "work/model"}));
    write_json(
        &repo_hidden,
        serde_json::json!({"model": "repo-hidden/model"}),
    );
    assert_eq!(
        Config::load(&work).unwrap().model,
        "work/model",
        "workdir beats repo root"
    );
    std::fs::remove_file(&work_file).unwrap();
    assert_eq!(Config::load(&work).unwrap().model, "repo-hidden/model");
    std::fs::remove_file(&repo_hidden).unwrap();
    assert_eq!(Config::load(&work).unwrap().model, "repo/model");
    std::fs::remove_file(&repo_file).unwrap();
    assert_eq!(Config::load(&work).unwrap().model, "global/model");
}

#[test]
fn auto_save_without_a_project_file_writes_repo_scope_and_never_global() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let target = repo.path().join(".opencoder").join("config.json");
    for route in [ConfigSaveRoute::Auto, ConfigSaveRoute::Project] {
        let resolved = Config::save_target_for(&work, route).unwrap();
        assert_eq!(resolved.route, ConfigSaveRoute::Project);
        assert_eq!(resolved.path, target);
    }
    let written = Config::save(&work, &serde_json::json!({"model": "prov/model"})).unwrap();
    assert_eq!(written, target, "Auto lands in the repo root");
    assert!(
        !home.path().join(".opencoder").exists(),
        "global is never written"
    );
    assert!(!work.join(".opencoder").exists(), "no workdir file appears");
    assert_eq!(Config::load(&work).unwrap().model, "prov/model");
    // A second Auto save keeps merging into the same file.
    Config::save(&work, &serde_json::json!({"fps": 12})).unwrap();
    assert_eq!(read_json(&target)["model"], "prov/model");
    assert_eq!(read_json(&target)["fps"], 12);
}

#[test]
fn workdir_level_file_shadows_the_repo_root_for_saves_too() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let repo_file = repo.path().join(".opencoder").join("config.json");
    write_json(&repo_file, serde_json::json!({"model": "repo/model"}));
    assert_eq!(
        Config::save(&work, &serde_json::json!({"fps": 5})).unwrap(),
        repo_file
    );
    let work_file = work.join("opencoder.json");
    write_json(&work_file, serde_json::json!({"model": "work/model"}));
    assert_eq!(
        Config::save(&work, &serde_json::json!({"fps": 6})).unwrap(),
        work_file,
        "the workdir file wins once it exists"
    );
    assert_eq!(read_json(&work_file)["fps"], 6);
    assert_eq!(
        read_json(&repo_file)["fps"],
        5,
        "the repo file is untouched"
    );
}

#[test]
fn global_route_writes_global_and_rejects_the_repo_env_key() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let global = home.path().join(".opencoder").join("config.json");
    let written = Config::save_with_route(
        &work,
        &serde_json::json!({"model": "prov/global"}),
        ConfigSaveRoute::Global,
    )
    .unwrap();
    assert_eq!(written, global);
    assert_eq!(Config::load(&work).unwrap().model, "prov/global");
    assert!(!repo.path().join(".opencoder").exists());

    for patch in [
        serde_json::json!({"project": {"env": "team"}}),
        serde_json::json!({"project": {"env": null}}),
    ] {
        let error = Config::save_with_route(&work, &patch, ConfigSaveRoute::Global)
            .expect_err("project.env must not be saved globally")
            .to_string();
        assert!(error.contains("repo-scoped"), "{error}");
        let error = Config::save_global(&patch)
            .expect_err("save_global refuses it too")
            .to_string();
        assert!(error.contains("repo-scoped"), "{error}");
    }
    assert!(read_json(&global).get("project").is_none());

    // An Env target is rejected the same way; the Project route is the way.
    let env = create_config_env("pinned").unwrap();
    let repo_file = repo.path().join("opencoder.json");
    write_json(
        &repo_file,
        serde_json::json!({"project": {"env": "pinned"}}),
    );
    let error = Config::save_with_route(
        &work,
        &serde_json::json!({"project": {"env": "other"}}),
        ConfigSaveRoute::EnvAware,
    )
    .expect_err("an Env cannot carry the repo selection")
    .to_string();
    assert!(error.contains("repo-scoped"), "{error}");
    assert!(read_json(&env.path.join("config.json"))
        .get("project")
        .is_none());
    assert_eq!(
        Config::save_with_route(
            &work,
            &serde_json::json!({"project": {"env": "pinned"}}),
            ConfigSaveRoute::Project,
        )
        .unwrap(),
        repo_file
    );
}

#[test]
fn domain_copy_on_write_keeps_global_entries_visible() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let global_mcp = home.path().join(".opencoder").join("mcp.json");
    let global_cli = home.path().join(".opencoder").join("cli.json");
    write_json(
        &global_mcp,
        serde_json::json!({"global-mcp": {"command": "global"}}),
    );
    write_json(&global_cli, cli("global"));
    let repo_mcp = repo.path().join(".opencoder").join("mcp.json");
    let written = Config::save(
        &work,
        &serde_json::json!({"mcp_servers": {"repo-mcp": {"command": "repo"}}}),
    )
    .unwrap();
    assert_eq!(written, repo_mcp, "Auto creates the repo-level domain file");
    assert_eq!(
        read_json(&repo_mcp),
        serde_json::json!({
            "global-mcp": {"command": "global"},
            "repo-mcp": {"command": "repo"}
        }),
        "the new file is seeded from the global one before merging"
    );
    assert_eq!(
        read_json(&global_mcp),
        serde_json::json!({"global-mcp": {"command": "global"}}),
        "the global file is left alone"
    );
    let loaded = Config::load(&work).unwrap();
    assert_eq!(
        loaded.mcp_servers.len(),
        2,
        "both servers load through the new file"
    );
    // A second save merges into the existing repo file (no re-seeding).
    Config::save(
        &work,
        &serde_json::json!({"mcp_servers": {"global-mcp": null}}),
    )
    .unwrap();
    assert_eq!(read_json(&repo_mcp).as_object().unwrap().len(), 1);
    assert!(read_json(&global_mcp).get("global-mcp").is_some());
    // Explicit global writes still go through the Global route.
    let written = Config::save_with_route(
        &work,
        &serde_json::json!({"cli": cli("explicit")}),
        ConfigSaveRoute::Global,
    )
    .unwrap();
    assert_eq!(written, global_cli);
    assert!(read_json(&global_cli)["explicit-cli"].is_object());
    assert!(!repo.path().join(".opencoder").join("cli.json").exists());
}
