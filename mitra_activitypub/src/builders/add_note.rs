use apx_sdk::constants::AP_PUBLIC;
use serde::Serialize;
use uuid::Uuid;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    relationships::queries::get_followers,
};
use mitra_utils::id::generate_ulid;

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    deliverer::Recipient,
    identifiers::{
        local_activity_id,
        local_actor_id,
        local_object_id,
        LocalActorCollection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::ADD,
};

#[derive(Serialize)]
struct AddNote {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    actor: String,
    id: String,
    object: String,
    target: String,

    to: Vec<String>,
    cc: Vec<String>,
}

fn build_add_note(
    instance_uri: &str,
    sender_username: &str,
    post_id: Uuid,
) -> AddNote {
    let actor_id = local_actor_id(instance_uri, sender_username);
    let activity_id = local_activity_id(instance_uri, ADD, generate_ulid());
    let object_id = local_object_id(instance_uri, post_id);
    let target_id = LocalActorCollection::Featured.of(&actor_id);
    let followers = LocalActorCollection::Followers.of(&actor_id);
    AddNote {
        _context: build_default_context(),
        activity_type: ADD.to_string(),
        actor: actor_id,
        id: activity_id,
        object: object_id,
        target: target_id,
        to: vec![AP_PUBLIC.to_string()],
        cc: vec![followers],
    }
}

pub(super) async fn get_add_note_recipients(
    db_client: &impl DatabaseClient,
    user_id: Uuid,
) -> Result<Vec<Recipient>, DatabaseError> {
    let followers = get_followers(db_client, user_id).await?;
    let mut recipients = vec![];
    for profile in followers {
        if let Some(remote_actor) = profile.actor_json {
            recipients.extend(Recipient::for_inbox(&remote_actor));
        };
    };
    Ok(recipients)
}

pub async fn prepare_add_note(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    sender: &UserAccountDetailed,
    post_id: Uuid,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let authority = Authority::from(instance);
    let activity = build_add_note(
        instance.uri_str(),
        &sender.profile.username,
        post_id,
    );
    let recipients = get_add_note_recipients(db_client, sender.id).await?;
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        sender,
        activity,
        recipients,
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";

    #[test]
    fn test_build_add_note() {
        let sender_username = "local";
        let post_id = generate_ulid();
        let activity = build_add_note(
            INSTANCE_URI,
            sender_username,
            post_id,
        );
        assert_eq!(activity.activity_type, "Add");
        assert_eq!(
            activity.actor,
            format!("{}/users/{}", INSTANCE_URI, sender_username),
        );
        assert_eq!(
            activity.object,
            format!("{}/objects/{}", INSTANCE_URI, post_id),
        );
        assert_eq!(
            activity.target,
            format!("{INSTANCE_URI}/users/{sender_username}/collections/featured"),
        );
        assert_eq!(activity.to, vec![AP_PUBLIC]);
        assert_eq!(
            activity.cc[0],
            format!("{INSTANCE_URI}/users/{sender_username}/followers"),
        );
    }
}
