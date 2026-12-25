use crate::error::AppError;
use uuid::Uuid;

#[derive(Default, Debug)]
pub(super) struct GraphQuery {
    pub centers: Vec<Uuid>,
    pub depth: Option<u8>,
    pub upstream_depth: Option<u8>,
    pub downstream_depth: Option<u8>,
    pub pinned_only: bool,
    pub expand_neighbors: bool,
    pub entity_type_ids: Vec<Uuid>,
    pub relationship_type_ids: Vec<Uuid>,
}

impl GraphQuery {
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let mut query = Self::default();
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            let invalid = || AppError::invalid(format!("invalid graph parameter {key}"));
            match key.as_ref() {
                "center" => query.centers.push(value.parse().map_err(|_| invalid())?),
                "depth" => query.depth = Some(value.parse().map_err(|_| invalid())?),
                "upstream_depth" => {
                    query.upstream_depth = Some(value.parse().map_err(|_| invalid())?);
                }
                "downstream_depth" => {
                    query.downstream_depth = Some(value.parse().map_err(|_| invalid())?);
                }
                "pinned_only" => query.pinned_only = value.parse().map_err(|_| invalid())?,
                "expand_neighbors" => {
                    query.expand_neighbors = value.parse().map_err(|_| invalid())?;
                }
                "entity_type_id" => query
                    .entity_type_ids
                    .push(value.parse().map_err(|_| invalid())?),
                "relationship_type_id" => {
                    query
                        .relationship_type_ids
                        .push(value.parse().map_err(|_| invalid())?);
                }
                _ => return Err(invalid()),
            }
        }
        query.centers.sort_unstable();
        query.centers.dedup();
        Ok(query)
    }

    /// Deterministic 64-bit FNV-1a hash of the normalized query for strong ETag derivation.
    pub fn canonical_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        let mut mix = |bytes: &[u8]| {
            for &b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        };
        let mut centers = self.centers.clone();
        centers.sort_unstable();
        centers.dedup();
        mix(&(centers.len() as u64).to_le_bytes());
        for id in &centers {
            mix(id.as_bytes());
        }
        mix(&[
            self.depth.map_or(0, |d| d.min(9) + 1),
            self.upstream_depth.map_or(0, |d| d.min(9) + 1),
            self.downstream_depth.map_or(0, |d| d.min(9) + 1),
            self.pinned_only as u8,
            self.expand_neighbors as u8,
        ]);
        let mut etypes = self.entity_type_ids.clone();
        etypes.sort_unstable();
        etypes.dedup();
        mix(&(etypes.len() as u64).to_le_bytes());
        for id in &etypes {
            mix(id.as_bytes());
        }
        let mut rtypes = self.relationship_type_ids.clone();
        rtypes.sort_unstable();
        rtypes.dedup();
        mix(&(rtypes.len() as u64).to_le_bytes());
        for id in &rtypes {
            mix(id.as_bytes());
        }
        h
    }
}
