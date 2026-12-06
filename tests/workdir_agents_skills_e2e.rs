//! Real-binary regression for the project-local skill catalog.
//!
//! Contract: skills dropped under `<workdir>/.agents/skills` join the
//! `[skills]` tail reminder that every Primary LLM payload carries — listed
//! by default (no config entry needed), BEFORE the config-enabled global
//! skills (same precedence `agent_pools::session_skill_roots` gives `$name`
//! resolution), shadowing a same-name global/builtin skill, with the header
//! naming BOTH roots. A workdir without `.agents/skills` keeps the legacy
//! global-only rendering byte-for-byte.
//!
//! Process-level form (rule 03, layer 2): the real `opencoder` binary in
//! headless `run` mode plus the loopback chat-completions LLM stub from
//! `tests/support`, everything under an isolated HOME/XDG sandbox. The
//! startup seeding writes the builtin `submit` pack into the sandbox HOME,
//! which is exactly the enabled-builtin baseline the assertions need. The
//! assertion target is the request payload itself, so the stub answers a
//! plain text reply — no real LLM involved (the `scripts/e2e-glm.sh` live
//! path does not apply here).

mod support;

use std::time::Duration;

use serde_json::{json, Value};
use support::llm_stub::LlmStub;

/// Upper bound for one headless CLI invocation (guards a hung process).
const RUN_DEADLINE: Duration = Duration::from_secs(60);

/// Per-test sandbox: one tempdir holds the project workdir (with its
/// `.opencoder` config) and an isolated HOME, so nothing leaks into the
/// developer's real `~/.opencoder` and the binary's startup seeding lands
/// in the sandbox.
struct Sandbox {
    workdir: std::path::PathBuf,
    home: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path().join("proj");
        let home = dir.path().join("home");
        std::fs::create_dir_all(workdir.join(".opencoder")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        Sandbox {
            workdir: workdir.canonicalize().unwrap(),
            home: home.canonicalize().unwrap(),
            _dir: dir,
        }
    }

    /// Point the binary at the loopback stub and enable `names` for global
    /// default injection via the project `skills.json` domain file.
    fn configure(&self, stub: &LlmStub, enabled: &[&str]) {
        std::fs::write(
            self.workdir.join(".opencoder").join("config.json"),
            format!("{{{}}}", stub.config_fragment()),
        )
        .unwrap();
        let mut skills = serde_json::Map::new();
        for name in enabled {
            skills.insert((*name).to_string(), json!({"enabled": true}));
        }
        std::fs::write(
            self.workdir.join(".opencoder").join("skills.json"),
            Value::Object(skills).to_string(),
        )
        .unwrap();
    }

    /// Write one workdir skill as `<workdir>/.agents/skills/<name>.md` and
    /// return the `.agents/skills` root the reminder header must name.
    fn write_skill(&self, name: &str, description: &str) -> std::path::PathBuf {
        let root = self.workdir.join(".agents").join("skills");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: {description}\n---\n{name}-BODY\n"),
        )
        .unwrap();
        root
    }

    fn global_skills_root(&self) -> std::path::PathBuf {
        self.home.join(".opencoder").join("skills")
    }

    /// Run the real binary headless with a fully isolated environment.
    async fn run(&self, prompt: &str) -> std::process::Output {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_opencoder"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_CONFIG_HOME", self.home.join("config-home"))
            .current_dir(&self.workdir)
            .arg("--workdir")
            .arg(&self.workdir)
            .args(["run", prompt])
            .kill_on_drop(true);
        tokio::time::timeout(RUN_DEADLINE, command.output())
            .await
            .expect("CLI timed out")
            .expect("spawn the opencoder binary")
    }
}

/// The `[skills]` tail reminder of the run: the LAST user message carrying
/// the marker across the captured requests (the reminder rides the main
/// turn's payload tail, after the real user text; the follow-up title/
/// summary request carries none).
fn skills_tail(requests: &[String]) -> String {
    assert!(!requests.is_empty(), "no LLM request reached the stub");
    for request in requests.iter().rev() {
        let body: Value = serde_json::from_str(request).unwrap();
        let messages = body["messages"].as_array().expect("chat messages array");
        if let Some(tail) = messages
            .iter()
            .filter(|m| m["role"] == "user")
            .filter_map(|m| m["content"].as_str())
            .rfind(|content| content.contains("[skills]"))
        {
            return tail.to_string();
        }
    }
    panic!(
        "no [skills] tail reminder in any of {} requests",
        requests.len()
    );
}

/// Workdir skills are injected by default and listed before the enabled
/// builtin `submit` (`zeta` sorts after `submit`, so entry order — not
/// alphabetical luck — must put the workdir skill first), and the header
/// names both roots.
#[tokio::test]
async fn workdir_agents_skills_listed_before_builtin_skills() {
    let stub = LlmStub::spawn_text(&["ok"]);
    let sandbox = Sandbox::new();
    sandbox.configure(&stub, &["submit"]);
    let wd_root = sandbox.write_skill("zeta", "Zeta workdir skill for e2e");

    let output = sandbox.run("inventory the available skills").await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let tail = skills_tail(&stub.wait_for_requests(1));
    let zeta = tail
        .find("- zeta: Zeta workdir skill for e2e")
        .expect("workdir skill listed: {tail}");
    let builtin = tail
        .find("- submit: Stage only meaningful files")
        .expect("enabled builtin skill listed: {tail}");
    assert!(
        zeta < builtin,
        "workdir entry precedes the builtin despite sort order: {tail}"
    );
    assert!(
        tail.contains(&wd_root.display().to_string()),
        "workdir root named in the header: {tail}"
    );
    assert!(
        tail.contains(&sandbox.global_skills_root().display().to_string()),
        "global root named too: {tail}"
    );
    assert!(
        tail.contains("under those directories first"),
        "plural guidance with two roots: {tail}"
    );
}

/// A same-name workdir skill shadows the builtin in the injected list:
/// exactly one `- submit:` entry carrying the workdir description, and the
/// builtin description is gone.
#[tokio::test]
async fn workdir_skill_shadows_same_name_builtin_skill() {
    let stub = LlmStub::spawn_text(&["ok"]);
    let sandbox = Sandbox::new();
    sandbox.configure(&stub, &["submit"]);
    sandbox.write_skill("submit", "Workdir submit override for e2e");

    let output = sandbox.run("inventory the available skills").await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let tail = skills_tail(&stub.wait_for_requests(1));
    assert_eq!(
        tail.matches("- submit:").count(),
        1,
        "exactly one submit entry: {tail}"
    );
    assert!(
        tail.contains("- submit: Workdir submit override for e2e"),
        "the workdir description wins: {tail}"
    );
    assert!(
        !tail.contains("Stage only meaningful files"),
        "the shadowed builtin description is gone: {tail}"
    );
}

/// Without `.agents/skills` the catalog stays byte-identical to the legacy
/// global-only rendering: old header naming only the global skills root, no
/// `.agents` path anywhere.
#[tokio::test]
async fn missing_agents_dir_keeps_legacy_catalog() {
    let stub = LlmStub::spawn_text(&["ok"]);
    let sandbox = Sandbox::new();
    sandbox.configure(&stub, &["submit"]);

    let output = sandbox.run("inventory the available skills").await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let tail = skills_tail(&stub.wait_for_requests(1));
    assert!(
        tail.contains(&format!(
            "[skills]\nEnabled skills live under {}:",
            sandbox.global_skills_root().display()
        )),
        "legacy single-root header: {tail}"
    );
    assert!(
        tail.contains("- submit: Stage only meaningful files"),
        "{tail}"
    );
    assert!(
        !tail.contains(".agents"),
        "no workdir path without a workdir catalog: {tail}"
    );
    assert!(
        tail.contains("under that directory first"),
        "legacy singular guidance retained: {tail}"
    );
}
