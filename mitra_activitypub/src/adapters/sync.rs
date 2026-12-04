use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_config::Instance;
use mitra_models::{
    accounts::{
        queries::{
            get_group_account_by_id,
            get_user_by_id,
        },
    },
    conversations::types::Conversation,
    groups::types::GroupType,
    database::{DatabaseClient, DatabaseError},
    posts::{
        queries::get_post_by_id,
        types::Visibility,
    },
};

use crate::{
    builders::{
        add_context_activity::prepare_add_context_activity,
        group_announce::prepare_group_announce,
    },
    vocabulary::DELETE,
};

/// Distributes activity to group followers if the group is local
async fn sync_fep_1b12_group(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    group_id: Uuid,
    activity: JsonValue,
    activity_visibility: Visibility,
) -> Result<(), DatabaseError> {
    let group = match get_group_account_by_id(db_client, group_id).await {
        Ok(group) => group,
        Err(DatabaseError::NotFound(_)) => return Ok(()), // remote group?
        Err(other_error) => return Err(other_error),
    };
    let group_type = group.profile.group_type()
        .ok_or(DatabaseError::type_error())?;
    // DMs are not synced
    let allowed = match group_type {
        GroupType::Public => vec![Visibility::Public],
        GroupType::Private => vec![Visibility::Group, Visibility::Conversation],
    };
    if allowed.contains(&activity_visibility) {
        let job_data = prepare_group_announce(
            db_client,
            instance,
            &group,
            activity,
        ).await?;
        job_data.enqueue(db_client).await?;
    } else {
        log::info!("not syncing {activity_visibility:?} activity");
    };
    Ok(())
}

/// Distributes activity to conversation participants if the owner is local
pub async fn sync_conversation(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    conversation: &Conversation,
    activity: JsonValue,
    activity_visibility: Visibility,
) -> Result<(), DatabaseError> {
    if let Some(group_id) = conversation.group_id {
        sync_fep_1b12_group(
            db_client,
            instance,
            group_id,
            activity,
            activity_visibility,
        ).await?;
        return Ok(());
    };
    let root = match get_post_by_id(db_client, conversation.root_id).await {
        Ok(root) => root,
        Err(DatabaseError::NotFound(_))
            if activity["type"].as_str() == Some(DELETE) =>
        {
            // Root has been deleted; nothing to do
            return Ok(());
        },
        Err(other_error) => return Err(other_error),
    };
    if !root.is_local() {
        // Conversation owner is remote
        return Ok(());
    };
    if activity_visibility == Visibility::Conversation {
        // Conversation activities are synced.
    } else if conversation.is_public()
        && instance.federation.fep_171b_public_enabled
    {
        if activity_visibility == Visibility::Public {
            // Public activities are synced if public sync is enabled.
        } else {
            log::info!("not syncing {activity_visibility:?} activity");
            return Ok(());
        }
    } else {
        // Replies that don't conform to FEP-171b are not synced.
        // DMs are not synced.
        // WARNING: activities with narrower visibility than the conversation
        // should not be synced (to protect privacy).
        return Ok(());
    };
    if let Some(ref conversation_audience) = conversation.audience {
        let conversation_owner = get_user_by_id(db_client, root.author.id).await?;
        prepare_add_context_activity(
            db_client,
            instance,
            &conversation_owner,
            conversation.id,
            &root,
            conversation_audience,
            activity,
        ).await?.enqueue(db_client).await?;
    } else {
        log::warn!("conversation audience is not known");
    };
    Ok(())
}
