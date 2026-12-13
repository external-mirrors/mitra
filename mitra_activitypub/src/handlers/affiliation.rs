use apx_sdk::{
    core::url::canonical::NonCanonicalUri,
};
use serde::Deserialize;
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_models::{
    database::{get_database_client, DatabaseConnectionPool},
    groups::helpers::update_affiliations,
    relationships::types::RelationshipType,
};

use crate::{
    builders::affiliation::{
        AFFILIATION_ADMIN,
        AFFILIATION_MEMBER,
    },
    errors::HandlerError,
    importers::{
        ActorIdResolver,
        ApClient,
        CollectionItem,
    },
    ownership::get_object_id,
};

#[derive(Deserialize)]
struct Affiliation {
    subject: NonCanonicalUri,
    relationship: String,
}

pub async fn handle_affiliations(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    group_id: Uuid,
    items: Vec<JsonValue>,
) -> Result<(), HandlerError> {
    let mut affiliations = vec![];
    for item in items {
        let affiliation: Affiliation = serde_json::from_value(item)?;
        let subject = ActorIdResolver::default().resolve(
            ap_client,
            db_pool,
            &affiliation.subject.to_string(),
        ).await?;
        let relationship_type = match affiliation.relationship.as_str() {
            AFFILIATION_ADMIN => RelationshipType::GroupAdmin,
            AFFILIATION_MEMBER => RelationshipType::GroupMember,
            _ => {
                // Ignore unknown affiliation types
                log::warn!(
                    "unknown affiliation: {}",
                    affiliation.relationship,
                );
                continue;
            },
        };
        affiliations.push((subject.id, relationship_type));
    };
    let db_client = &mut **get_database_client(db_pool).await?;
    update_affiliations(
        db_client,
        group_id,
        affiliations,
        false, // update all affiliations
    ).await?;
    Ok(())
}

pub async fn handle_fep_1b12_moderators(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    group_id: Uuid,
    items: Vec<CollectionItem>,
) -> Result<(), HandlerError> {
    let mut affiliations = vec![];
    for item in items {
        let item_id = match item {
            CollectionItem::Id(item_id) => item_id.to_string(),
            CollectionItem::Trusted(item_value) =>
                get_object_id(&item_value)?.to_string(),
        };
        let subject = ActorIdResolver::default().resolve(
            ap_client,
            db_pool,
            &item_id,
        ).await?;
        affiliations.push((subject.id, RelationshipType::GroupAdmin));
    };
    let db_client = &mut **get_database_client(db_pool).await?;
    update_affiliations(
        db_client,
        group_id,
        affiliations,
        true, // only admins
    ).await?;
    Ok(())
}
