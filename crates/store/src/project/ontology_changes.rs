//! Domain model and pure validation for Project/Initiative Ontology change links.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;

pub const DEFAULT_ONTOLOGY_ENV: &str = "debug";
pub const MAX_ONTOLOGY_CHANGE_NOTE_CHARS: usize = 2000;
pub const MAX_ONTOLOGY_CHANGE_BATCH: usize = 200;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OntologyChangeError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OntologyChangeScope {
    Project,
    Initiative,
}

impl OntologyChangeScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Initiative => "initiative",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "project" => Some(Self::Project),
            "initiative" => Some(Self::Initiative),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OntologyTargetKind {
    Entity,
    Relationship,
}

impl OntologyTargetKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Entity => "entity",
            Self::Relationship => "relationship",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "entity" => Some(Self::Entity),
            "relationship" => Some(Self::Relationship),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OntologyChangeAction {
    Create,
    Update,
    Delete,
}

impl OntologyChangeAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "create" => Some(Self::Create),
            "update" => Some(Self::Update),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectOntologyChange {
    pub id: String,
    pub scope_type: OntologyChangeScope,
    pub scope_id: String,
    pub env_key: String,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub action: OntologyChangeAction,
    pub note: String,
    pub recorded_revision: Option<i64>,
    pub recorded_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectOntologySkip {
    pub scope_type: OntologyChangeScope,
    pub scope_id: String,
    pub note: String,
    pub skipped_by: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOntologyChange {
    pub env_key: String,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub action: OntologyChangeAction,
    pub note: String,
    pub recorded_revision: Option<i64>,
    pub recorded_by: Option<String>,
}

/// Normalize an Ontology environment key (defaults to `"debug"`).
pub fn normalize_env_key(raw: Option<&str>) -> Result<String, OntologyChangeError> {
    let key = raw.map(str::trim).unwrap_or(DEFAULT_ONTOLOGY_ENV);
    let key = if key.is_empty() {
        DEFAULT_ONTOLOGY_ENV
    } else {
        key
    };
    if key.len() > 64
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(OntologyChangeError::Invalid(
            "invalid ontology env_key: expected 1-64 ASCII letters, digits, '-' or '_'".into(),
        ));
    }
    Ok(key.to_owned())
}

/// Validate and canonicalize a hyphenated UUID string (`8-4-4-4-12` lowercase hex).
pub fn normalize_target_id(raw: &str) -> Result<String, OntologyChangeError> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 36 {
        return Err(OntologyChangeError::Invalid(format!(
            "invalid ontology target_id (expected UUID): {trimmed}"
        )));
    }
    for (idx, &byte) in bytes.iter().enumerate() {
        let is_hyphen = matches!(idx, 8 | 13 | 18 | 23);
        if is_hyphen {
            if byte != b'-' {
                return Err(OntologyChangeError::Invalid(format!(
                    "invalid ontology target_id (expected UUID): {trimmed}"
                )));
            }
        } else if !byte.is_ascii_hexdigit() {
            return Err(OntologyChangeError::Invalid(format!(
                "invalid ontology target_id (expected UUID): {trimmed}"
            )));
        }
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Trim and bound a change note.
pub fn normalize_note(raw: &str) -> Result<String, OntologyChangeError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_ONTOLOGY_CHANGE_NOTE_CHARS {
        return Err(OntologyChangeError::Invalid(format!(
            "ontology change note must not exceed {MAX_ONTOLOGY_CHANGE_NOTE_CHARS} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validate and normalize a batch of ontology change entries, rejecting
/// empty non-replace batches, oversize batches, and duplicate targets.
pub fn validate_batch(
    entries: &[NewOntologyChange],
    allow_empty: bool,
) -> Result<Vec<NewOntologyChange>, OntologyChangeError> {
    if entries.is_empty() && !allow_empty {
        return Err(OntologyChangeError::Invalid(
            "at least one ontology change entry is required".into(),
        ));
    }
    if entries.len() > MAX_ONTOLOGY_CHANGE_BATCH {
        return Err(OntologyChangeError::Invalid(format!(
            "ontology change batch exceeds limit of {MAX_ONTOLOGY_CHANGE_BATCH}"
        )));
    }
    let mut seen = HashSet::with_capacity(entries.len());
    let mut normalized = Vec::with_capacity(entries.len());
    for entry in entries {
        let env_key = normalize_env_key(Some(&entry.env_key))?;
        let target_id = normalize_target_id(&entry.target_id)?;
        let note = normalize_note(&entry.note)?;
        if entry.recorded_revision.is_some_and(|rev| rev < 0) {
            return Err(OntologyChangeError::Invalid(
                "recorded_revision must be non-negative".into(),
            ));
        }
        let key = (env_key.clone(), entry.target_kind, target_id.clone());
        if !seen.insert(key) {
            return Err(OntologyChangeError::Invalid(format!(
                "duplicate ontology change target in request: {} {}",
                entry.target_kind.as_str(),
                target_id
            )));
        }
        normalized.push(NewOntologyChange {
            env_key,
            target_kind: entry.target_kind,
            target_id,
            action: entry.action,
            note,
            recorded_revision: entry.recorded_revision,
            recorded_by: entry
                .recorded_by
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
        });
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_round_trips_and_rejects_unknown_values() {
        for v in [
            OntologyChangeScope::Project,
            OntologyChangeScope::Initiative,
        ] {
            assert_eq!(OntologyChangeScope::parse(v.as_str()), Some(v));
        }
        for v in [OntologyTargetKind::Entity, OntologyTargetKind::Relationship] {
            assert_eq!(OntologyTargetKind::parse(v.as_str()), Some(v));
        }
        for v in [
            OntologyChangeAction::Create,
            OntologyChangeAction::Update,
            OntologyChangeAction::Delete,
        ] {
            assert_eq!(OntologyChangeAction::parse(v.as_str()), Some(v));
        }
        assert_eq!(OntologyChangeScope::parse("todo"), None);
        assert_eq!(OntologyTargetKind::parse("aspect"), None);
        assert_eq!(OntologyChangeAction::parse("patch"), None);
    }

    #[test]
    fn normalizers_canonicalize_and_reject_invalid_inputs() {
        assert_eq!(normalize_env_key(None).unwrap(), "debug");
        assert_eq!(normalize_env_key(Some("  ")).unwrap(), "debug");
        assert_eq!(normalize_env_key(Some("prod_v2-a")).unwrap(), "prod_v2-a");
        assert!(normalize_env_key(Some("bad/env")).is_err());
        assert!(normalize_env_key(Some(&"a".repeat(65))).is_err());

        assert_eq!(
            normalize_target_id("  A9FE918A-9674-FCC2-B8B1-81D1D53C04D3 ").unwrap(),
            "a9fe918a-9674-fcc2-b8b1-81d1d53c04d3"
        );
        assert!(normalize_target_id("not-a-uuid").is_err());
        assert!(normalize_target_id("a9fe918a-9674-fcc2-b8b1-81d1d53c04dg").is_err());

        assert_eq!(
            normalize_note("  updated schema  ").unwrap(),
            "updated schema"
        );
        assert!(normalize_note(&"x".repeat(MAX_ONTOLOGY_CHANGE_NOTE_CHARS + 1)).is_err());
    }

    #[test]
    fn validate_batch_rejects_empty_duplicates_and_oversize() {
        assert!(validate_batch(&[], false).is_err());
        assert!(validate_batch(&[], true).unwrap().is_empty());

        let sample = NewOntologyChange {
            env_key: "debug".into(),
            target_kind: OntologyTargetKind::Entity,
            target_id: "00000000-0000-4000-8000-000000000001".into(),
            action: OntologyChangeAction::Update,
            note: "note".into(),
            recorded_revision: Some(2),
            recorded_by: Some(" editor ".into()),
        };
        let valid = validate_batch(std::slice::from_ref(&sample), false).unwrap();
        assert_eq!(valid[0].recorded_by.as_deref(), Some("editor"));

        assert!(validate_batch(&[sample.clone(), sample.clone()], false).is_err());

        let mut negative_rev = sample.clone();
        negative_rev.recorded_revision = Some(-1);
        assert!(validate_batch(&[negative_rev], false).is_err());

        let mut too_many = Vec::new();
        for i in 0..=MAX_ONTOLOGY_CHANGE_BATCH {
            too_many.push(NewOntologyChange {
                target_id: format!("00000000-0000-4000-8000-{i:012x}"),
                ..sample.clone()
            });
        }
        assert!(validate_batch(&too_many, false).is_err());
    }
}
