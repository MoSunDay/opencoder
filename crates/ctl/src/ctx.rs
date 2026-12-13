//! Connection flags override environment values, then local file defaults.
//! Credential files are read only when their source wins resolution.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::http;

pub struct Ctx {
    /// Server base URL, normalized without a trailing slash.
    pub server: String,
    /// None means that no Authorization header is sent.
    pub token: Option<String>,
    pub verbose: bool,
    pub http: reqwest::Client,
}

fn strip_spa_category_path(url: &str) -> &str {
    let scheme_end = match url.find("://") {
        Some(idx) => idx + 3,
        None => return url,
    };
    let Some(path_offset) = url[scheme_end..].find('/') else {
        return url;
    };
    let path_start = scheme_end + path_offset;
    let path = &url[path_start..];
    for &cat in opencoder_core::identity::permissions::SPA_CATEGORY_PATHS {
        if path == cat || path.ends_with(cat) {
            return url[..url.len() - cat.len()].trim_end_matches('/');
        }
    }
    url
}

fn clean_url(value: &str, source: &str) -> Result<String> {
    let trimmed = value.trim();
    anyhow::ensure!(!trimmed.is_empty(), "{source} contains an empty server URL");
    anyhow::ensure!(
        trimmed.starts_with("http://") || trimmed.starts_with("https://"),
        "{source} must be an http(s) URL, got {trimmed:?}"
    );
    let without_fragment = trimmed.split('#').next().unwrap_or("");
    let without_query = without_fragment.split('?').next().unwrap_or("");
    let base = strip_spa_category_path(without_query.trim_end_matches('/'));
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    anyhow::ensure!(
        base.len() > scheme_end,
        "{source} contains an empty server host, got {trimmed:?}"
    );
    Ok(base.to_owned())
}

fn token_value(value: String, source: &str) -> Result<String> {
    let token = value.trim();
    anyhow::ensure!(!token.is_empty(), "{source} contains an empty token");
    Ok(token.to_owned())
}

/// Resolve connection values, reading a selected credential file when needed.
pub fn resolve_with_env(
    server: Option<&str>,
    token: Option<&str>,
    token_file: Option<&Path>,
    verbose: bool,
    env: impl Fn(&str) -> Option<String>,
) -> Result<(String, String)> {
    let _ = verbose;
    let server = match server {
        Some(value) => clean_url(value, "--server")?,
        None => match env("OPENCODER_SERVER_URL") {
            Some(value) => clean_url(&value, "OPENCODER_SERVER_URL")?,
            None => anyhow::bail!("server URL required: configure ctl.json, pass --server, or set OPENCODER_SERVER_URL"),
        },
    };
    anyhow::ensure!(
        token.is_none() || token_file.is_none(),
        "--token and --token-file are mutually exclusive"
    );
    let token = if let Some(value) = token {
        token_value(value.to_owned(), "--token")?
    } else if let Some(path) = token_file {
        let value = std::fs::read_to_string(path)
            .with_context(|| format!("read token file {}", path.display()))?;
        token_value(value, "token file")?
    } else {
        match env("OPENCODER_SERVER_TOKEN") {
            Some(value) => token_value(value, "OPENCODER_SERVER_TOKEN")?,
            None => anyhow::bail!(
                "bearer token required: configure ctl.json, pass --token/--token-file, or set OPENCODER_SERVER_TOKEN; use --no-auth only when server authentication is disabled"
            ),
        }
    };
    Ok((server, token))
}

pub fn resolve(
    client_config: Option<&Path>,
    server: Option<&str>,
    token: Option<&str>,
    token_file: Option<PathBuf>,
    no_auth: bool,
    verbose: bool,
) -> Result<Ctx> {
    let env = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
    let path = crate::connection::default_path(env);
    let defaults = crate::connection::load(client_config, path.as_deref())?;
    let options =
        crate::connection::merge(server, token, token_file.as_deref(), verbose, defaults, env);
    anyhow::ensure!(
        !no_auth || (token.is_none() && token_file.is_none()),
        "--no-auth conflicts with --token and --token-file"
    );
    let (server, token) = if no_auth || !options.auth_enabled {
        (
            clean_url(
                options.server.as_deref().context("server URL required")?,
                "server",
            )?,
            None,
        )
    } else {
        let (server, token) = resolve_with_env(
            options.server.as_deref(),
            options.token.as_deref(),
            options.token_file.as_deref(),
            options.verbose,
            |_| None,
        )?;
        (server, Some(token))
    };
    Ok(Ctx {
        server,
        token,
        verbose: options.verbose,
        http: http::client()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn flags_win_over_env() {
        let env = |k: &str| match k {
            "OPENCODER_SERVER_URL" => Some("http://env:9000/".into()),
            "OPENCODER_SERVER_TOKEN" => Some("env-token".into()),
            _ => None,
        };
        let (server, token) = resolve_with_env(
            Some("http://flag:8080/"),
            Some("flag-token"),
            None,
            false,
            env,
        )
        .unwrap();
        assert_eq!(server, "http://flag:8080");
        assert_eq!(token, "flag-token");
    }

    #[test]
    fn env_fallback_and_trailing_slash_trim() {
        let env = |k: &str| match k {
            "OPENCODER_SERVER_URL" => Some("http://env:9000//".into()),
            "OPENCODER_SERVER_TOKEN" => Some("env-token".into()),
            _ => None,
        };
        let (server, token) = resolve_with_env(None, None, None, false, env).unwrap();
        assert_eq!(server, "http://env:9000");
        assert_eq!(token, "env-token");
    }

    #[test]
    fn missing_server_or_token_is_an_error() {
        assert!(resolve_with_env(None, Some("t"), None, false, no_env).is_err());
        assert!(resolve_with_env(Some("http://x"), None, None, false, no_env).is_err());
    }

    #[test]
    fn token_and_token_file_conflict() {
        assert!(resolve_with_env(
            Some("http://x"),
            Some("t"),
            Some(Path::new("/tmp/f")),
            false,
            no_env
        )
        .is_err());
    }

    #[test]
    fn non_http_scheme_rejected() {
        assert!(resolve_with_env(Some("ftp://x"), Some("t"), None, false, no_env).is_err());
    }

    #[test]
    fn copied_web_router_and_hash_urls_normalize_to_api_base() {
        for (raw, want) in [
            (
                "http://192.168.31.159:8091/#project=pg-1",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/project",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/project/#project=pg-1",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/project#project=pg-1&todo=pt-2",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/agent#chat",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/agent#chat?node=node04&new=1",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/ontology#entities",
                "http://192.168.31.159:8091",
            ),
            (
                "http://192.168.31.159:8091/admin#users",
                "http://192.168.31.159:8091",
            ),
            (
                "https://proxy.example/console/agent#chat",
                "https://proxy.example/console",
            ),
            (
                "https://proxy.example/console/project#project=pg-1",
                "https://proxy.example/console",
            ),
            (
                "https://proxy.example/console/",
                "https://proxy.example/console",
            ),
            (
                "http://192.168.31.159:8091/myproject",
                "http://192.168.31.159:8091/myproject",
            ),
        ] {
            let (server, _) = resolve_with_env(Some(raw), Some("t"), None, false, no_env).unwrap();
            assert_eq!(server, want, "raw={raw}");
        }
    }
}
