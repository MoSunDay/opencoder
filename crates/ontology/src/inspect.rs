//! Read-only Ontology snapshot seam for cross-module inspection (e.g. Project change & conflict checks).

use crate::{
    database::{Store, REQUEST_CONNECTION},
    domain::{Entity, EntityType, Relationship, RelationshipType},
    error::AppError,
    http::AppState,
};

#[derive(Clone, Debug)]
pub struct OntologyInspectSnapshot {
    pub env_key: String,
    pub env_num: i64,
    pub entity_types: Vec<EntityType>,
    pub relationship_types: Vec<RelationshipType>,
    pub entities: Vec<Entity>,
    pub relationships: Vec<Relationship>,
}

impl AppState {
    /// Read a consistent read-only snapshot of entity/relationship definitions and
    /// published records (including soft-deleted records so historical links can
    /// detect deleted targets) for an active, ready environment.
    pub async fn inspect_snapshot(&self, env: &str) -> Result<OntologyInspectSnapshot, AppError> {
        let state = self.clone();
        let env_key = env.to_owned();
        let active = crate::mutations::Active::new(self.database.clone());
        tokio::spawn(async move {
            let _active = active;
            let result = state
                .database
                .db
                .read(move |connection| async move {
                    let store = Store {
                        connection: connection.clone(),
                        include_pending: false,
                    };
                    REQUEST_CONNECTION
                        .scope(connection, async {
                            let environment = store.environment(&env_key).await?;
                            if environment.is_deleted
                                || environment.initialization_status != "ready"
                            {
                                return Err(AppError::NotFound);
                            }
                            let env_num = environment.env_num;
                            let entity_types = store.entity_types(env_num, true).await?;
                            let relationship_types =
                                store.relationship_types(env_num, true).await?;
                            let entities = store.all_entities_including_deleted(env_num).await?;
                            let relationships = store.relationships(env_num, None, true).await?;
                            Ok(OntologyInspectSnapshot {
                                env_key: environment.env_key,
                                env_num,
                                entity_types,
                                relationship_types,
                                entities,
                                relationships,
                            })
                        })
                        .await
                        .map_err(anyhow::Error::from)
                })
                .await;
            result.map_err(|error| match error.downcast::<AppError>() {
                Ok(error) => error,
                Err(error) => AppError::from(error),
            })
        })
        .await
        .map_err(|error| AppError::dependency(error.to_string()))?
    }
}
