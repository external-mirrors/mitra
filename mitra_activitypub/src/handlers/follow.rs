use apx_sdk::deserialization::deserialize_into_object_id;
use serde::Deserialize;
use serde_json::{Value as JsonValue};

use mitra_models::{
    accounts::queries::get_managed_account_by_id,
    database::{
        get_database_client,
        DatabaseConnectionPool,
        DatabaseError,
    },
    notifications::helpers::{
        create_follow_request_notification,
        create_group_membership_request_notifications,
    },
    relationships::queries::create_remote_follow_request_opt,
};
use mitra_validators::{
    activitypub::validate_any_object_id,
};

use crate::{
    adapters::follow_requests::accept_and_add_follower,
    authority::Authority,
    builders::accept_follow::prepare_accept_follow,
    identifiers::canonicalize_id,
    importers::{ActorIdResolver, ApClient},
};

use super::{Descriptor, HandlerResult};

#[derive(Deserialize)]
struct Follow {
    id: String,
    #[serde(deserialize_with = "deserialize_into_object_id")]
    actor: String,
    #[serde(deserialize_with = "deserialize_into_object_id")]
    object: String,
}

pub async fn handle_follow(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
) -> HandlerResult {
    // Follow(Person)
    let follow: Follow = serde_json::from_value(activity)?;
    let source_profile = ActorIdResolver::default().only_remote().resolve(
        ap_client,
        db_pool,
        &follow.actor,
    ).await?;
    let source_actor = source_profile.actor_json
        .expect("actor data should be present");
    let target_profile = ActorIdResolver::default()
        .include_automated_accounts()
        .resolve(ap_client, db_pool, &follow.object)
        .await?;
    // Create new follow request or update activity ID on existing one,
    // because latest activity ID might be needed to process Undo(Follow)
    let canonical_activity_id = canonicalize_id(&follow.id)?;
    validate_any_object_id(&canonical_activity_id.to_string())?;
    let db_client = &mut **get_database_client(db_pool).await?;
    let (follow_request, follow_request_created) = create_remote_follow_request_opt(
        db_client,
        source_profile.id,
        target_profile.id,
        &canonical_activity_id.to_string(),
    ).await?;
    let target_account = if target_profile.is_local() {
        get_managed_account_by_id(db_client, target_profile.id).await?
    } else {
        // Activity has been performed by a portable account
        return Ok(Some(Descriptor::object("Actor")));
    };
    if follow_request_created && target_account.profile().manually_approves_followers {
        if target_account.profile().is_group() {
            create_group_membership_request_notifications(
                db_client,
                follow_request.target_id,
            ).await?;
        } else {
            create_follow_request_notification(
                db_client,
                follow_request.source_id,
                follow_request.target_id,
            ).await?;
        };
    } else {
        #[cfg(feature = "mini")]
        if !follow_request_created {
            // Don't auto-accept repeated requests
            log::warn!("follow request has already been accepted");
            return Ok(Some(Descriptor::object("Actor")));
        };
        let authority = Authority::from(&ap_client.instance);
        match accept_and_add_follower(
            authority.root(),
            db_client,
            follow_request.id,
        ).await {
            Ok(_) => (),
            // Proceed even if relationship already exists
            Err(DatabaseError::AlreadyExists(_)) => (),
            Err(other_error) => return Err(other_error.into()),
        };
        // Send Accept activity even if follow request has already been processed
        prepare_accept_follow(
            db_client,
            &ap_client.instance,
            &target_account,
            &source_actor,
            &canonical_activity_id.to_string(),
        ).await?.enqueue(db_client).await?;
    };
    Ok(Some(Descriptor::object("Actor")))
}
