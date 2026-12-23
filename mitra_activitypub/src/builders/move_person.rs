use apx_sdk::constants::AP_PUBLIC;
use serde::Serialize;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    profiles::types::DbActor,
};
use mitra_utils::id::generate_ulid;

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    deliverer::Recipient,
    identifiers::{
        local_activity_id,
        local_actor_id,
        LocalActorCollection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::MOVE,
};

#[derive(Serialize)]
struct MovePerson {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    id: String,
    actor: String,
    object: String,
    target: String,

    to: String,
    cc: String,
}

/// https://codeberg.org/fediverse/fep/src/branch/main/fep/7628/fep-7628.md
fn build_move_person(
    instance_uri: &str,
    sender: &UserAccountDetailed,
    linked_actor_id: &str,
    pull_mode: bool,
) -> MovePerson {
    // Move(Person) is idempotent so its ID can be random
    let activity_id = local_activity_id(instance_uri, MOVE, generate_ulid());
    let actor_id = local_actor_id(instance_uri, &sender.profile.username);
    let followers = LocalActorCollection::Followers.of(&actor_id);
    let (object_id, target_id) = if pull_mode {
        (linked_actor_id.to_string(), actor_id.clone())
    } else {
        (actor_id.clone(), linked_actor_id.to_string())
    };
    MovePerson {
        _context: build_default_context(),
        activity_type: MOVE.to_string(),
        id: activity_id,
        actor: actor_id.clone(),
        object: object_id,
        target: target_id,
        to: AP_PUBLIC.to_string(),
        cc: followers,
    }
}

pub async fn prepare_move_person(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    sender: &UserAccountDetailed,
    linked_actor_id: &str,
    pull_mode: bool,
    followers: Vec<DbActor>,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let authority = Authority::from(instance);
    let activity = build_move_person(
        instance.uri_str(),
        sender,
        linked_actor_id,
        pull_mode,
    );
    let recipients = followers.iter()
        .flat_map(Recipient::for_inbox)
        .collect();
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
    use mitra_models::profiles::types::DbActorProfile;
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";

    #[test]
    fn test_build_move_person() {
        let sender = UserAccountDetailed {
            profile: DbActorProfile::local_for_test("testuser"),
            ..Default::default()
        };
        let from_actor_id = "https://server0.org/users/test";
        let activity = build_move_person(
            INSTANCE_URI,
            &sender,
            from_actor_id,
            true,
        );

        assert_eq!(activity.activity_type, "Move");
        assert_eq!(
            activity.actor,
            "https://social.example/users/testuser",
        );
        assert_eq!(activity.object, from_actor_id);
        assert_eq!(activity.target, activity.actor);
        assert_eq!(
            activity.to,
            "https://www.w3.org/ns/activitystreams#Public",
        );
        assert_eq!(
            activity.cc,
            "https://social.example/users/testuser/followers",
        );
    }
}
