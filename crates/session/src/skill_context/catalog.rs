//! `[skills]` tail-reminder catalog: WHICH skills the model is told about.
//!
//! Split out of `skill_context.rs` (that file owns delivery + reminder
//! gating; this module owns the injected list only). Two roots feed the
//! catalog:
//!
//! - project-local `<workdir>/.agents/skills` (layout per
//!   [`opencoder_core::discover_in`], root from
//!   [`crate::agent_pools::workdir_skills_root`]) — listed BY DEFAULT so a
//!   skill that travels with the repository is usable without config
//!   edits; an explicit `enabled: false` in config turns one off (without
//!   that lever a workdir skill could never be silenced, since it is not
//!   written by the `/skill` menu, which persists only global toggles);
//! - the global skills dir — the legacy rule, unchanged: listed only when
//!   config enables the name.
//!
//! Merge order mirrors `$name` resolution
//! ([`crate::agent_pools::session_skill_roots`]): workdir entries first
//! (name-sorted by discovery), then the remaining global entries, and a
//! same-name workdir entry shadows the global one (first-wins). The
//! reminder header names both roots only when at least one workdir entry
//! survived; without workdir entries the text is byte-identical to the
//! legacy global-only rendering.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use opencoder_core::{discover_in, skills_dir, Config};

use crate::agent_pools::workdir_skills_root;

/// Enabled-skill catalog for an explicit discovery root: the intersection of
/// `config.enabled_skill_names()` with `discover_in(root)`, sorted by name.
pub fn catalog_entries_in(root: &Path, config: &Config) -> Vec<(String, String)> {
    let enabled = config.enabled_skill_names();
    if enabled.is_empty() {
        return Vec::new();
    }
    discover_in(root)
        .into_iter()
        .filter(|s| enabled.iter().any(|n| n == &s.name))
        .map(|s| (s.name, s.description))
        .collect()
}

/// Project-local catalog for `workdir`: every skill discovered under
/// `<workdir>/.agents/skills` (both `<name>.md` and `<name>/SKILL.md`
/// layouts), minus the ones config EXPLICITLY disables. Missing or
/// unreadable directory yields an empty list (same contract as
/// [`opencoder_core::discover_in`]).
pub fn workdir_entries(workdir: &Path, config: &Config) -> Vec<(String, String)> {
    discover_in(&workdir_skills_root(workdir))
        .into_iter()
        .filter(|s| !config.skills.get(&s.name).is_some_and(|c| !c.enabled))
        .map(|s| (s.name, s.description))
        .collect()
}

/// Workdir-first merge: `workdir` entries keep their discovery (name) order
/// and shadow same-name `global` entries; survivors of the global list
/// follow. Also deduplicates within `workdir` itself (first occurrence
/// wins) so a name present as both `<name>.md` and `<name>/SKILL.md` is
/// listed once.
pub fn merge_catalog(
    workdir: Vec<(String, String)>,
    global: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut merged: Vec<(String, String)> = Vec::with_capacity(workdir.len() + global.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (name, description) in workdir.into_iter().chain(global) {
        if seen.insert(name.clone()) {
            merged.push((name, description));
        }
    }
    merged
}

/// Merged catalog for a session: workdir skills (default-on) first, then
/// config-enabled global skills, same-name workdir shadows global. Returns
/// the merged list plus the workdir root to name in the reminder header —
/// `Some` only when at least one workdir entry survived the merge, so the
/// header annotates the second root exactly when it contributes entries.
/// `workdir = None` (or a missing `.agents/skills`) degrades to the legacy
/// global-only catalog with no header annotation.
pub fn catalog_entries(
    config: &Config,
    workdir: Option<&Path>,
) -> (Vec<(String, String)>, Option<PathBuf>) {
    let global = match skills_dir() {
        Some(dir) => catalog_entries_in(&dir, config),
        None => Vec::new(),
    };
    let Some(dir) = workdir else {
        return (global, None);
    };
    let local = workdir_entries(dir, config);
    let root = (!local.is_empty()).then(|| workdir_skills_root(dir));
    (merge_catalog(local, global), root)
}

/// Pure builder for the reminder text. Empty string when both inputs are
/// empty; otherwise the `[skills]` and/or `[active skill]` sections joined
/// by a blank line. `workdir_root` is `Some` only when the catalog carries
/// project-local entries: the header then names BOTH roots (workdir first,
/// matching the listing order) and the guidance line switches to the plural
/// form. Without it the output is byte-identical to the legacy global-only
/// rendering.
pub fn reminder_text(
    catalog: &[(String, String)],
    active_path: Option<&str>,
    workdir_root: Option<&Path>,
) -> String {
    let mut sections: Vec<String> = Vec::new();
    if !catalog.is_empty() {
        // Display path for the reminder: the real skills dir when resolvable,
        // else the canonical `~/.opencoder/skills` location (still actionable
        // even when the home directory could not be resolved).
        let global = skills_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "~/.opencoder/skills".to_string());
        let (under, where_word) = match workdir_root {
            Some(dir) => (
                format!("{} and {global}", dir.display()),
                "those directories",
            ),
            None => (global, "that directory"),
        };
        let mut lines = vec![format!("[skills]\nEnabled skills live under {under}:")];
        for (name, description) in catalog {
            lines.push(match description.as_str() {
                "" => format!("- {name}"),
                d => format!("- {name}: {d}"),
            });
        }
        lines.push(format!(
            "When a task matches an enabled skill, read its SKILL.md file \
             under {where_word} first, then follow it."
        ));
        sections.push(lines.join("\n"));
    }
    if let Some(path) = active_path {
        sections.push(format!(
            "[active skill]\nAn active skill is in effect: {path}\n\
             Its full body (or a truncated version) is loaded into the conversation above \
             as a `[skill loaded]` message; if you cannot find it there (e.g. after \
             compaction), read that file, then follow it."
        ));
    }
    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::config::SkillConfig;

    /// Write one skill as `<root>/<name>.md` with frontmatter description.
    fn write_flat(root: &Path, name: &str, description: &str) {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(
            root.join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: {description}\n---\n{name}-BODY\n"),
        )
        .unwrap();
    }

    #[test]
    fn catalog_entries_in_intersects_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        for (f, front) in [
            ("beta.md", "---\nname: beta\ndescription: B\n---\nb"),
            ("alpha.md", "---\nname: alpha\ndescription: A\n---\na"),
        ] {
            std::fs::write(dir.path().join(f), front).unwrap();
        }
        let mut cfg = Config::default();
        assert!(
            catalog_entries_in(dir.path(), &cfg).is_empty(),
            "nothing enabled"
        );
        let sc = SkillConfig { enabled: true };
        cfg.skills.insert("beta".into(), sc);
        let got = catalog_entries_in(dir.path(), &cfg);
        assert_eq!(
            got,
            vec![("beta".into(), "B".into())],
            "enabled only, by name"
        );
    }

    #[test]
    fn workdir_entries_discover_both_layouts_and_tolerate_missing_dir() {
        let workdir = tempfile::tempdir().unwrap();
        let cfg = Config::default();
        // Missing `.agents/skills`: empty, never an error.
        assert!(workdir_entries(workdir.path(), &cfg).is_empty());
        // Both on-disk layouts surface, sorted by name.
        let root = workdir.path().join(".agents").join("skills");
        write_flat(&root, "zeta", "flat file");
        let packed = root.join("alpha");
        std::fs::create_dir_all(&packed).unwrap();
        std::fs::write(
            packed.join("SKILL.md"),
            "---\nname: alpha\ndescription: packed dir\n---\nbody",
        )
        .unwrap();
        assert_eq!(
            workdir_entries(workdir.path(), &cfg),
            vec![
                ("alpha".into(), "packed dir".into()),
                ("zeta".into(), "flat file".into()),
            ],
            "default-on, both layouts, name order"
        );
    }

    #[test]
    fn workdir_entries_explicit_disable_removes_one() {
        let workdir = tempfile::tempdir().unwrap();
        let root = workdir.path().join(".agents").join("skills");
        write_flat(&root, "on", "kept");
        write_flat(&root, "off", "silenced");
        let mut cfg = Config::default();
        cfg.skills
            .insert("off".into(), SkillConfig { enabled: false });
        cfg.skills
            .insert("on".into(), SkillConfig { enabled: true });
        assert_eq!(
            workdir_entries(workdir.path(), &cfg),
            vec![("on".into(), "kept".into())],
            "explicit enabled:false silences a workdir skill"
        );
    }

    #[test]
    fn merge_catalog_workdir_first_then_global_shadowed() {
        let merged = merge_catalog(
            vec![
                ("zeta".into(), "workdir".into()),
                ("alpha".into(), "workdir".into()),
            ],
            vec![
                ("alpha".into(), "global".into()),
                ("mid".into(), "global".into()),
            ],
        );
        assert_eq!(
            merged,
            vec![
                ("zeta".into(), "workdir".into()),
                ("alpha".into(), "workdir".into()),
                ("mid".into(), "global".into()),
            ],
            "workdir entries keep their order first; same-name global shadowed"
        );
        // A name present twice inside the workdir list itself lists once.
        let deduped = merge_catalog(
            vec![
                ("dup".into(), "first".into()),
                ("dup".into(), "second".into()),
            ],
            vec![],
        );
        assert_eq!(deduped, vec![("dup".into(), "first".into())]);
    }

    #[test]
    fn reminder_text_sections() {
        let _env = crate::test_env::env_lock();
        assert_eq!(
            reminder_text(&[], None, None),
            "",
            "neither section -> empty"
        );
        let catalog = vec![
            ("alpha".into(), "A skill".into()),
            ("plain".into(), String::new()),
        ];
        let both = reminder_text(&catalog, Some("/skills/x/SKILL.md"), None);
        let head = "[skills]\nEnabled skills live under";
        assert!(
            both.starts_with(head) && both.contains("- alpha: A skill\n- plain\n"),
            "{both}"
        );
        assert!(
            both.contains("under that directory first"),
            "singular guidance without a workdir root: {both}"
        );
        let active = "\n\n[active skill]\nAn active skill is in effect: /skills/x/SKILL.md";
        assert!(
            both.contains(active),
            "sections joined by a blank line: {both}"
        );
        assert!(
            both.contains("as a `[skill loaded]` message"),
            "activation section points at the loaded message: {both}"
        );
        assert!(
            both.contains("read that file, then follow it"),
            "read fallback retained: {both}"
        );
        let catalog_only = reminder_text(&catalog, None, None);
        assert!(catalog_only.contains("[skills]") && !catalog_only.contains("[active skill]"));
        let active_only = reminder_text(&[], Some("/p"), None);
        assert!(active_only.starts_with("[active skill]\n"), "{active_only}");
    }

    #[test]
    fn reminder_text_workdir_root_names_both_dirs_in_order() {
        let _env = crate::test_env::env_lock();
        let catalog = vec![("beta".into(), "B".into())];
        let text = reminder_text(&catalog, None, Some(Path::new("/w/.agents/skills")));
        assert!(
            text.starts_with("[skills]\nEnabled skills live under /w/.agents/skills and "),
            "workdir root first, global second: {text}"
        );
        assert!(
            text.contains("under those directories first"),
            "plural guidance with two roots: {text}"
        );
    }
}
