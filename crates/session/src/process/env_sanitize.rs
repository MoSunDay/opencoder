//! Minimal allowlisted environment sanitization for non-root Operator subprocesses (03-4).
//!
//! Ensures non-root Operator workloads receive ONLY a minimal safe base environment
//! (`HOME`, `TMPDIR`, `USER`, `LOGNAME`, `SHELL`, `PATH`, `LANG`, `LC_ALL`, `LC_CTYPE`,
//! `TERM`, `TZ`) plus Operator-explicit env pairs, while stripping all root daemon
//! environment variables (`OPENCODER_SERVER_TOKEN`, `OPENCODER_ADMIN_TOKEN`,
//! `SSH_AUTH_SOCK`, host secrets, etc.).

use opencoder_core::platform::RunAsIdentity;
use std::collections::BTreeMap;

const HOST_ALLOWLIST: &[&str] = &["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "TZ"];
const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const DEFAULT_LANG: &str = "C.UTF-8";
const DEFAULT_TERM: &str = "xterm-256color";

const FORBIDDEN_EXACT: &[&str] = &[
    "OPENCODER_SERVER_TOKEN",
    "OPENCODER_ADMIN_TOKEN",
    "OPENCODER_NODE_TOKEN",
    "OPENCODER_CONTROL_TOKEN",
    "OPENCODER_API_TOKEN",
    "OPENCODER_AUTH_TOKEN",
    "OPENCODER_JWT_SECRET",
    "OPENCODER_TOKEN",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "SUDO_USER",
    "SUDO_UID",
    "SUDO_GID",
    "SUDO_COMMAND",
    "XDG_RUNTIME_DIR",
];

/// Returns `true` for daemon / control-plane / root-session environment keys that
/// MUST NEVER reach a non-root isolated Operator child process.
pub fn is_forbidden_daemon_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    if FORBIDDEN_EXACT.contains(&upper.as_str()) {
        return true;
    }
    upper.starts_with("OPENCODER_SERVER_")
        || upper.starts_with("OPENCODER_ADMIN_")
        || upper.starts_with("OPENCODER_NODE_")
        || upper.starts_with("OPENCODER_CONTROL_")
        || upper.starts_with("OPENCODER_AUTH_")
        || upper.ends_with("_ADMIN_TOKEN")
        || upper.ends_with("_SERVER_TOKEN")
        || upper.ends_with("_NODE_TOKEN")
}

fn default_shell() -> &'static str {
    if std::path::Path::new("/bin/bash").is_file() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

/// Construct the complete environment for a non-root Operator subprocess:
/// 1. Start from an empty map (callers MUST call `cmd.env_clear()` first).
/// 2. Copy ONLY `HOST_ALLOWLIST` keys from `host_env` (with safe fallbacks for
///    `PATH`, `LANG`, `TERM`).
/// 3. Set `USER`, `LOGNAME`, and `SHELL` from `identity` (never inherited from root).
/// 4. Overlay `explicit_env` while stripping any forbidden daemon/control-plane keys
///    and refusing `HOME=/root` for non-root UIDs.
pub fn build_isolated_env<H, E>(
    identity: &RunAsIdentity,
    host_env: H,
    explicit_env: E,
) -> BTreeMap<String, String>
where
    H: IntoIterator<Item = (String, String)>,
    E: IntoIterator<Item = (String, String)>,
{
    let mut env = BTreeMap::new();
    for (k, v) in host_env {
        if HOST_ALLOWLIST.contains(&k.as_str()) {
            env.insert(k, v);
        }
    }
    env.entry("PATH".into())
        .or_insert_with(|| DEFAULT_PATH.to_owned());
    env.entry("LANG".into())
        .or_insert_with(|| DEFAULT_LANG.to_owned());
    env.entry("TERM".into())
        .or_insert_with(|| DEFAULT_TERM.to_owned());
    env.insert("SHELL".into(), default_shell().to_owned());

    if let Some(username) = identity
        .username
        .as_deref()
        .filter(|u| !u.is_empty() && *u != "root")
    {
        env.insert("USER".into(), username.to_owned());
        env.insert("LOGNAME".into(), username.to_owned());
    }

    for (k, v) in explicit_env {
        if is_forbidden_daemon_env_key(&k) {
            continue;
        }
        if k == "HOME" && identity.uid != 0 && v.trim().trim_end_matches('/') == "/root" {
            continue;
        }
        env.insert(k, v);
    }
    env
}

/// Defense-in-depth sanitizer used inside `supervisor_main` before spawning the
/// dropped-privilege child, in case the supervisor was invoked with an unsanitized
/// environment.
#[cfg(target_os = "linux")]
pub fn sanitize_supervisor_child_env<I>(
    identity: &RunAsIdentity,
    inherited: I,
) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut env = BTreeMap::new();
    for (k, v) in inherited {
        if is_forbidden_daemon_env_key(&k) {
            continue;
        }
        if k == "HOME" && identity.uid != 0 && v.trim().trim_end_matches('/') == "/root" {
            continue;
        }
        env.insert(k, v);
    }
    env.entry("PATH".into())
        .or_insert_with(|| DEFAULT_PATH.to_owned());
    env.entry("LANG".into())
        .or_insert_with(|| DEFAULT_LANG.to_owned());
    env.entry("TERM".into())
        .or_insert_with(|| DEFAULT_TERM.to_owned());
    if let Some(username) = identity
        .username
        .as_deref()
        .filter(|u| !u.is_empty() && *u != "root")
    {
        env.insert("USER".into(), username.to_owned());
        env.insert("LOGNAME".into(), username.to_owned());
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> RunAsIdentity {
        RunAsIdentity {
            uid: 1501,
            gid: 1501,
            groups: vec![1501],
            username: Some("op-alice".into()),
        }
    }

    #[test]
    fn build_isolated_env_keeps_minimal_allowlist_and_strips_root_daemon_secrets() {
        let host = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("HOME".into(), "/root".into()),
            ("USER".into(), "root".into()),
            ("OPENCODER_SERVER_TOKEN".into(), "secret-tok-123".into()),
            ("OPENCODER_ADMIN_TOKEN".into(), "admin-tok-456".into()),
            ("SSH_AUTH_SOCK".into(), "/root/.ssh/agent".into()),
            (
                "DATABASE_URL".into(),
                "postgres://root:pw@localhost/db".into(),
            ),
            ("AWS_SECRET_ACCESS_KEY".into(), "aws-secret".into()),
        ];
        let explicit = vec![
            ("HOME".into(), "/home/op-alice".into()),
            ("TMPDIR".into(), "/home/op-alice/tmp".into()),
            ("MY_APP_ENV".into(), "staging".into()),
            ("OPENCODER_SERVER_TOKEN".into(), "injected-token".into()),
        ];
        let env = build_isolated_env(&id(), host, explicit);

        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/op-alice"));
        assert_eq!(
            env.get("TMPDIR").map(String::as_str),
            Some("/home/op-alice/tmp")
        );
        assert_eq!(env.get("USER").map(String::as_str), Some("op-alice"));
        assert_eq!(env.get("LOGNAME").map(String::as_str), Some("op-alice"));
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(env.get("LANG").map(String::as_str), Some("en_US.UTF-8"));
        assert_eq!(env.get("MY_APP_ENV").map(String::as_str), Some("staging"));

        for forbidden in [
            "OPENCODER_SERVER_TOKEN",
            "OPENCODER_ADMIN_TOKEN",
            "SSH_AUTH_SOCK",
            "DATABASE_URL",
            "AWS_SECRET_ACCESS_KEY",
        ] {
            assert!(
                !env.contains_key(forbidden),
                "env must not leak {forbidden}: {env:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sanitize_supervisor_child_env_strips_control_plane_tokens_and_root_home() {
        let dirty = vec![
            ("HOME".into(), "/root".into()),
            ("USER".into(), "root".into()),
            ("OPENCODER_SERVER_TOKEN".into(), "secret".into()),
            ("SSH_AUTH_SOCK".into(), "/tmp/agent".into()),
            ("CUSTOM_OK".into(), "yes".into()),
        ];
        let clean = sanitize_supervisor_child_env(&id(), dirty);
        assert!(!clean.contains_key("HOME"));
        assert!(!clean.contains_key("OPENCODER_SERVER_TOKEN"));
        assert!(!clean.contains_key("SSH_AUTH_SOCK"));
        assert_eq!(clean.get("USER").map(String::as_str), Some("op-alice"));
        assert_eq!(clean.get("LOGNAME").map(String::as_str), Some("op-alice"));
        assert_eq!(clean.get("CUSTOM_OK").map(String::as_str), Some("yes"));
    }
}
