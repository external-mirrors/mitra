use apx_sdk::{
    core::url::canonical::NonCanonicalUri,
    constants::AP_PUBLIC,
};
use serde::Serialize;
use serde_json::{Value as JsonValue};

use mitra_config::Instance;
use mitra_models::{
    accounts::types::AutomatedAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    groups::types::GroupType,
    profiles::types::DbActorProfile,
};
use mitra_utils::id::generate_ulid;

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    forwarder::Deliverable,
    identifiers::{
        local_activity_id_canonical,
        local_actor_id_canonical,
        LocalActorCollection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::ANNOUNCE,
};

#[derive(Serialize)]
struct GroupAnnounce {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    id: NonCanonicalUri,
    actor: NonCanonicalUri,
    object: JsonValue,

    audience: NonCanonicalUri,
    to: Vec<NonCanonicalUri>,
    cc: Vec<NonCanonicalUri>,
}

fn build_group_announce(
    authority: &Authority,
    group: &DbActorProfile,
    group_activity: JsonValue,
) -> GroupAnnounce {
    let id_builder = authority.id_builder();
    let canonical_actor_id = local_actor_id_canonical(
        authority.root(),
        group.id,
        &group.username,
    );
    let canonical_activity_id = local_activity_id_canonical(
        authority.root(),
        ANNOUNCE,
        generate_ulid(),
    );
    let canonical_followers =
        LocalActorCollection::Followers.of(&canonical_actor_id.to_string());
    let (primary_audience, secondary_audience) = match group.group_type() {
        Some(GroupType::Public) => (
            vec![id_builder.build_unchecked(AP_PUBLIC)],
            vec![id_builder.build_unchecked(&canonical_followers)],
        ),
        Some(GroupType::Private) => (
            vec![id_builder.build_unchecked(&canonical_followers)],
            vec![],
        ),
        _ => (vec![], vec![]),
    };
    GroupAnnounce {
        _context: build_default_context(),
        activity_type: ANNOUNCE.to_owned(),
        id: id_builder.build(&canonical_activity_id),
        actor: id_builder.build(&canonical_actor_id),
        object: group_activity,
        audience: id_builder.build(&canonical_actor_id),
        to: primary_audience,
        cc: secondary_audience,
    }
}

impl Deliverable for GroupAnnounce {
    fn to(&self) -> &[NonCanonicalUri] { &self.to }
    fn cc(&self) -> &[NonCanonicalUri] { &self.cc }
}

pub async fn prepare_group_announce(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    sender: &AutomatedAccountDetailed,
    group_activity: JsonValue,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let authority = Authority::from(instance);
    let group_announce = build_group_announce(
        &authority,
        &sender.profile,
        group_activity,
    );
    let recipients = group_announce.get_recipients(db_client).await?;
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        sender,
        group_announce,
        recipients,
    ).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use mitra_models::{
        profiles::types::{ActorType, DbActorProfile},
    };
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";

    #[test]
    fn test_build_group_announce() {
        let authority = Authority::server_unchecked(INSTANCE_URI);
        let group = {
            let mut profile = DbActorProfile::local_for_test("group");
            profile.actor_type = ActorType::Group;
            profile
        };
        let group_activity = json!({"type": "Create"});
        let activity = build_group_announce(
            &authority,
            &group,
            group_activity.clone(),
        );
        assert_eq!(activity.activity_type, "Announce");
        assert!(
            activity.id.to_string()
                .starts_with("https://social.example/activities/announce")
        );
        assert_eq!(
            activity.actor.to_string(),
            "https://social.example/users/group",
        );
        assert_eq!(activity.object, group_activity);
        assert_eq!(activity.audience, activity.actor);
        assert_eq!(activity.to[0].to_string(), AP_PUBLIC);
        assert_eq!(
            activity.cc[0].to_string(),
            "https://social.example/users/group/followers",
        );
    }

    #[test]
    fn test_build_group_announce_private_group() {
        let authority = Authority::server_unchecked(INSTANCE_URI);
        let group = {
            let mut profile = DbActorProfile::local_for_test("group");
            profile.actor_type = ActorType::Group;
            profile.manually_approves_followers = true;
            profile
        };
        let group_activity = json!({"type": "Create"});
        let activity = build_group_announce(
            &authority,
            &group,
            group_activity.clone(),
        );
        assert_eq!(activity.audience, activity.actor);
        assert_eq!(activity.to.len(), 1);
        assert_eq!(
            activity.to[0].to_string(),
            "https://social.example/users/group/followers",
        );
        assert_eq!(activity.cc.is_empty(), true);
    }
}
