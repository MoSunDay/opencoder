use super::*;

impl FleetStore {
    pub async fn ensure_root_operator(&self, node_id: &str) -> Result<OperatorSpec> {
        let node_id = node_id.to_owned();
        self.db
            .write(move |conn| async move {
                FleetConnection { conn }
                    .ensure_root_operator(&node_id)
                    .await
            })
            .await
    }

    pub async fn upsert_operator(&self, spec: &OperatorSpec) -> Result<()> {
        let spec = spec.to_owned();
        self.db
            .write(move |conn| async move { FleetConnection { conn }.upsert_operator(&spec).await })
            .await
    }

    pub async fn get_operator(&self, id: &str) -> Result<Option<OperatorSpec>> {
        let id = id.to_owned();
        self.db
            .read_one(move |conn| async move { FleetConnection { conn }.get_operator(&id).await })
            .await
    }

    pub async fn get_operator_by_name(
        &self,
        node_id: &str,
        name: &str,
    ) -> Result<Option<OperatorSpec>> {
        let node_id = node_id.to_owned();
        let name = name.to_owned();
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }
                    .get_operator_by_name(&node_id, &name)
                    .await
            })
            .await
    }

    pub async fn list_operators(&self, node_id: Option<&str>) -> Result<Vec<OperatorSpec>> {
        let node_id = node_id.map(str::to_owned);
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }
                    .list_operators(node_id.as_deref())
                    .await
            })
            .await
    }

    pub async fn delete_operator(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.db
            .write(move |conn| async move { FleetConnection { conn }.delete_operator(&id).await })
            .await
    }

    pub async fn bind_execution_operator(
        &self,
        execution_id: &str,
        operator_id: &str,
        node_id: &str,
        created_at: i64,
    ) -> Result<()> {
        let execution_id = execution_id.to_owned();
        let operator_id = operator_id.to_owned();
        let node_id = node_id.to_owned();
        self.db
            .write(move |conn| async move {
                FleetConnection { conn }
                    .bind_execution_operator(&execution_id, &operator_id, &node_id, created_at)
                    .await
            })
            .await
    }

    pub async fn execution_operator(&self, execution_id: &str) -> Result<Option<String>> {
        let execution_id = execution_id.to_owned();
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }
                    .execution_operator(&execution_id)
                    .await
            })
            .await
    }

    pub async fn execution_operators_map(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let ids = ids.to_owned();
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }.execution_operators_map(&ids).await
            })
            .await
    }

    pub async fn indexes_by_operator(
        &self,
        operator_id: &str,
        kind: Option<ExecutionKind>,
        limit: u32,
    ) -> Result<Vec<ExecutionIndex>> {
        let operator_id = operator_id.to_owned();
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }
                    .indexes_by_operator(&operator_id, kind, limit)
                    .await
            })
            .await
    }

    pub async fn count_active_executions_for_operator(&self, operator_id: &str) -> Result<u64> {
        let operator_id = operator_id.to_owned();
        self.db
            .read_one(move |conn| async move {
                FleetConnection { conn }
                    .count_active_executions_for_operator(&operator_id)
                    .await
            })
            .await
    }
}
