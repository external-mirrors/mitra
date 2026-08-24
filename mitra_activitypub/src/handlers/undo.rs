use apx_sdk::{
    deserialization::{deserialize_into_object_id, object_to_id},
};
use serde::Deserialize;
use serde_json::{Value as JsonValue};

use mitra_models::{
    database::{
        db_client_await,
        get_database_client,
        DatabaseConnectionPool,
        DatabaseError,
    },
    posts::queries::{
        delete_repost,
        get_post_by_id,
        get_remote_repost_by_activity_id,
    },
    profiles::queries::{
        get_profile_by_id,
        get_remote_profile_by_actor_id,
    },
    reactions::queries::{
        delete_reaction,
        get_remote_reaction_by_activity_id,
    },
    relationships::queries::get_follow_request_by_remote_activity_id,
};
use mitra_validators::errors::ValidationError;

use crate::{
    adapters::follow_requests::unfollow_and_leave,
    builders::add_context_activity::sync_conversation,
    c2s::followers::remove_follower,
    identifiers::canonicalize_id,
    importers::{ActorIdResolver, ApClient},
    vocabulary::{ANNOUNCE, FOLLOW, LIKE},
};

use super::{Descriptor, HandlerResult};

#[derive(Deserialize)]
struct UndoFollow {
    actor: String,
    object: JsonValue,
}

/// Special handler for Undo with embedded Follow
async fn handle_undo_follow(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
) -> HandlerResult {
    let undo: UndoFollow = serde_json::from_value(activity)?;
    let canonical_actor_id = canonicalize_id(&undo.actor)?;
    let source_profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool),
        &canonical_actor_id.to_string(),
    ).await?;
    // Use object because activity ID might not be present
    let target_actor_id = object_to_id(&undo.object["object"])
        .map_err(|_| ValidationError("invalid follow activity object"))?;
    let target_profile = ActorIdResolver::default()
        .include_automated_accounts()
        .resolve(ap_client, db_pool, &target_actor_id)
        .await?;
    let db_client = &mut **get_database_client(db_pool).await?;
    match unfollow_and_leave(
        db_client,
        &source_profile,
        &target_profile,
    ).await {
        Ok(_) => {
            if target_profile.has_portable_account() {
                // Not to be confused with relationships::helpers::remove_follower
                remove_follower(db_client, &source_profile, &target_profile).await?;
            };
        },
        // Ignore Undo if relationship doesn't exist
        Err(DatabaseError::NotFound(_)) => return Ok(None),
        Err(other_error) => return Err(other_error.into()),
    };
    Ok(Some(Descriptor::object(FOLLOW)))
}

#[derive(Deserialize)]
struct Undo {
    #[serde(deserialize_with = "deserialize_into_object_id")]
    actor: String,
    #[serde(deserialize_with = "deserialize_into_object_id")]
    object: String,
}

pub async fn handle_undo(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
) -> HandlerResult {
    if let Some(FOLLOW) = activity["object"]["type"].as_str() {
        // Undo() with nested follow activity
        return handle_undo_follow(ap_client, db_pool, activity).await;
    };

    let undo: Undo = serde_json::from_value(activity.clone())?;
    let canonical_actor_id = canonicalize_id(&undo.actor)?;
    let actor_profile = ActorIdResolver::default().only_remote().resolve(
        ap_client,
        db_pool,
        &canonical_actor_id.to_string(),
    ).await?;
    let canonical_object_id = canonicalize_id(&undo.object)?;

    let db_client = &mut **get_database_client(db_pool).await?;
    match get_follow_request_by_remote_activity_id(
        db_client,
        &canonical_object_id.to_string(),
    ).await {
        Ok(follow_request) => {
            // Undo(Follow)
            if follow_request.source_id != actor_profile.id {
                return Err(ValidationError("actor is not a follower").into());
            };
            let target = get_profile_by_id(db_client, follow_request.target_id).await?;
            unfollow_and_leave(
                db_client,
                &actor_profile,
                &target,
            ).await?;
            if target.has_portable_account() {
                remove_follower(db_client, &actor_profile, &target).await?;
            };
            return Ok(Some(Descriptor::object(FOLLOW)));
        },
        Err(DatabaseError::NotFound(_)) => (), // try other object types
        Err(other_error) => return Err(other_error.into()),
    };

    match get_remote_reaction_by_activity_id(
        db_client,
        &canonical_object_id.to_string(),
    ).await {
        Ok(reaction) => {
            // Undo(Like), Undo(EmojiReact), Undo(Dislike)
            if reaction.author_id != actor_profile.id {
                return Err(ValidationError("actor is not an author").into());
            };
            let post = get_post_by_id(db_client, reaction.post_id).await?;
            delete_reaction(
                db_client,
                reaction.author_id,
                reaction.post_id,
                reaction.content.as_deref(),
            ).await?;
            sync_conversation(
                db_client,
                &ap_client.instance,
                post.expect_conversation(),
                activity,
                reaction.visibility,
            ).await?;
            Ok(Some(Descriptor::object(LIKE)))
        },
        Err(DatabaseError::NotFound(_)) => {
            // Undo(Announce)
            let repost = match get_remote_repost_by_activity_id(
                db_client,
                &canonical_object_id.to_string(),
            ).await {
                Ok(repost) => repost,
                // Ignore undo if neither reaction nor repost is found
                Err(DatabaseError::NotFound(_)) => return Ok(None),
                Err(other_error) => return Err(other_error.into()),
            };
            if repost.author.id != actor_profile.id {
                return Err(ValidationError("actor is not an author").into());
            };
            delete_repost(db_client, repost.id).await?;
            Ok(Some(Descriptor::object(ANNOUNCE)))
        },
        Err(other_error) => Err(other_error.into()),
    }
}
