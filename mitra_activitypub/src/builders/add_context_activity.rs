// https://codeberg.org/fediverse/fep/src/branch/main/fep/171b/fep-171b.md
use serde::Serialize;
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    posts::{
        types::PostDetailed,
    },
};
use mitra_utils::id::generate_ulid;

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    identifiers::{
        local_activity_id,
        local_actor_id,
        local_conversation_history_collection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::{ADD, ORDERED_COLLECTION},
};

use super::note::get_note_recipients;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    #[serde(rename = "type")]
    collection_type: String,
    id: String,
    attributed_to: String,
}

#[derive(Serialize)]
struct AddContextActivity {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    actor: String,
    id: String,
    object: JsonValue,
    target: Target,

    to: Vec<String>,
}

fn build_add_context_activity(
    instance_uri: &str,
    sender_username: &str,
    conversation_id: Uuid,
    conversation_audience: &str,
    activity: JsonValue,
) -> AddContextActivity {
    let authority = Authority::server_unchecked(instance_uri);
    let actor_id = local_actor_id(instance_uri, sender_username);
    let activity_id = local_activity_id(instance_uri, ADD, generate_ulid());
    let target_id = local_conversation_history_collection(
        &authority,
        conversation_id,
    );
    AddContextActivity {
        _context: build_default_context(),
        activity_type: ADD.to_string(),
        actor: actor_id.clone(),
        id: activity_id,
        object: activity,
        target: Target {
            id: target_id,
            collection_type: ORDERED_COLLECTION.to_string(),
            attributed_to: actor_id,
        },
        to: vec![conversation_audience.to_string()],
    }
}

pub async fn prepare_add_context_activity(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    conversation_owner: &UserAccountDetailed,
    conversation_id: Uuid,
    conversation_root: &PostDetailed,
    conversation_audience: &str,
    conversation_activity: JsonValue,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    assert_eq!(conversation_owner.id, conversation_root.author.id);
    let conversation = conversation_root.expect_conversation();
    assert_eq!(conversation_id, conversation.id);
    let authority = Authority::from(instance);
    let activity = build_add_context_activity(
        instance.uri_str(),
        &conversation_owner.profile.username,
        conversation_id,
        conversation_audience,
        conversation_activity,
    );
    let recipients = get_note_recipients(db_client, conversation_root).await?;
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        conversation_owner,
        activity,
        recipients,
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";

    #[test]
    fn test_build_add_context_activity() {
        let owner_username = "test";
        let conversation_id = generate_ulid();
        let conversation_audience = "https://social.example/users/test/followers";
        let conversation_activity = serde_json::json!({
            "type": "Create",
        });
        let activity = build_add_context_activity(
            INSTANCE_URI,
            owner_username,
            conversation_id,
            conversation_audience,
            conversation_activity.clone(),
        );
        assert_eq!(activity.activity_type, "Add");
        assert_eq!(activity.actor, "https://social.example/users/test");
        assert_eq!(activity.object, conversation_activity);
        assert_eq!(
            activity.target.id,
            format!("https://social.example/collections/conversations/{conversation_id}/history"),
        );
        assert_eq!(activity.target.attributed_to, activity.actor);
        assert_eq!(activity.to, vec![conversation_audience.to_string()]);
    }
}
