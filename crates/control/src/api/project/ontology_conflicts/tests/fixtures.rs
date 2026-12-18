use super::super::*;
use opencoder_ontology::{
    DataLevel, Entity, EntityType, OntologyInspectSnapshot, Relationship, RelationshipType,
};
use uuid::Uuid;

pub(super) fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

pub(super) fn goal(id: &str, title: &str, status: ProjectGoalStatus) -> ProjectGoalRecord {
    ProjectGoalRecord {
        summary: Default::default(),
        people: Default::default(),
        id: id.into(),
        title: title.into(),
        detail_md: None,
        status,
        sort: 0,
        created_at: 1,
        updated_at: 1,
    }
}

pub(super) fn init(id: &str, goal_id: Option<&str>, title: &str) -> ProjectInitiativeRecord {
    ProjectInitiativeRecord {
        summary: Default::default(),
        people: Default::default(),
        id: id.into(),
        goal_id: goal_id.map(str::to_owned),
        title: title.into(),
        detail_md: None,
        sort: 0,
        created_at: 1,
        updated_at: 1,
    }
}

pub(super) fn change(
    id: &str,
    scope_type: OntologyChangeScope,
    scope_id: &str,
    target_kind: OntologyTargetKind,
    target_id: Uuid,
    action: OntologyChangeAction,
    rev: Option<i64>,
) -> ProjectOntologyChange {
    ProjectOntologyChange {
        id: id.into(),
        scope_type,
        scope_id: scope_id.into(),
        env_key: "debug".into(),
        target_kind,
        target_id: target_id.to_string(),
        action,
        note: format!("note-{id}"),
        recorded_revision: rev,
        recorded_by: Some("tester".into()),
        created_at: 10,
        updated_at: 10,
    }
}

pub(super) fn sample_snapshot() -> (
    HashMap<String, OntologyInspectSnapshot>,
    Uuid,
    Uuid,
    Uuid,
    Uuid,
    Uuid,
) {
    let type_svc = uuid(1);
    let type_dir = uuid(2);
    let rel_dep = uuid(10);
    let rel_dir = uuid(11);
    let e_a = uuid(100);
    let e_b = uuid(101);
    let e_c = uuid(102);
    let e_dir = uuid(103);
    let r_ab = uuid(200);
    let r_dir_ac = uuid(201);

    let snap = OntologyInspectSnapshot {
        env_key: "debug".into(),
        env_num: 1,
        entity_types: vec![
            EntityType {
                id: type_svc,
                env_num: 1,
                type_key: "service".into(),
                name: "服务".into(),
                description: String::new(),
                is_system: false,
                revision: 1,
                is_deleted: false,
            },
            EntityType {
                id: type_dir,
                env_num: 1,
                type_key: "directory".into(),
                name: "目录".into(),
                description: String::new(),
                is_system: true,
                revision: 1,
                is_deleted: false,
            },
        ],
        relationship_types: vec![
            RelationshipType {
                id: rel_dep,
                env_num: 1,
                type_key: "depends_on".into(),
                name: "依赖".into(),
                description: String::new(),
                is_directory_membership: false,
                is_system: true,
                source_entity_type_id: None,
                target_entity_type_ids: vec![],
                revision: 1,
                is_deleted: false,
            },
            RelationshipType {
                id: rel_dir,
                env_num: 1,
                type_key: "belongs_to".into(),
                name: "属于".into(),
                description: String::new(),
                is_directory_membership: true,
                is_system: true,
                source_entity_type_id: None,
                target_entity_type_ids: vec![],
                revision: 1,
                is_deleted: false,
            },
        ],
        entities: vec![
            Entity {
                id: e_a,
                env_num: 1,
                entity_type_id: type_svc,
                name: "Component A".into(),
                description: "desc a".into(),
                data_level: DataLevel::Stable,
                revision: 3,
                is_deleted: false,
            },
            Entity {
                id: e_b,
                env_num: 1,
                entity_type_id: type_svc,
                name: "Component B".into(),
                description: "desc b".into(),
                data_level: DataLevel::Draft,
                revision: 1,
                is_deleted: false,
            },
            Entity {
                id: e_c,
                env_num: 1,
                entity_type_id: type_svc,
                name: "Component C".into(),
                description: "desc c".into(),
                data_level: DataLevel::Draft,
                revision: 2,
                is_deleted: true,
            },
            Entity {
                id: e_dir,
                env_num: 1,
                entity_type_id: type_dir,
                name: "Dir Root".into(),
                description: String::new(),
                data_level: DataLevel::Draft,
                revision: 1,
                is_deleted: false,
            },
        ],
        relationships: vec![
            Relationship {
                id: r_ab,
                env_num: 1,
                relationship_type_id: rel_dep,
                source_entity_id: e_a,
                target_entity_id: e_b,
                description: "A depends on B".into(),
                revision: 1,
                is_deleted: false,
                is_pinned: false,
            },
            Relationship {
                id: r_dir_ac,
                env_num: 1,
                relationship_type_id: rel_dir,
                source_entity_id: e_a,
                target_entity_id: e_dir,
                description: "dir membership".into(),
                revision: 1,
                is_deleted: false,
                is_pinned: false,
            },
        ],
    };
    let mut map = HashMap::new();
    map.insert("debug".into(), snap);
    (map, e_a, e_b, e_c, e_dir, r_ab)
}
