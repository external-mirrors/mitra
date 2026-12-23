use serde::Serialize;
use uuid::Uuid;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    posts::types::PostDetailed,
    profiles::types::DbActorProfile,
};

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    identifiers::{
        compatible_profile_actor_id,
        local_activity_id_unified,
        local_actor_id_unified,
    },
    queues::OutgoingActivityJobData,
    vocabulary::UNDO,
};

use super::like::{
    get_like_audience,
    get_like_recipients,
    local_like_activity_id,
};

#[derive(Serialize)]
pub struct UndoLike {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    id: String,
    actor: String,
    object: String,

    to: Vec<String>,
    cc: Vec<String>,
}

pub fn build_undo_like(
    authority: &Authority,
    actor_profile: &DbActorProfile,
    post: &PostDetailed,
    reaction_id: Uuid,
    reaction_has_deprecated_ap_id: bool,
) -> UndoLike {
    let object_id = local_like_activity_id(
        authority,
        reaction_id,
        reaction_has_deprecated_ap_id,
    );
    let activity_id = local_activity_id_unified(authority, UNDO, reaction_id);
    let actor_id = local_actor_id_unified(authority, actor_profile.id, &actor_profile.username);
    let post_author_id =
        compatible_profile_actor_id(authority, &post.author);
    let (primary_audience, secondary_audience) =
        get_like_audience(&post_author_id, post.visibility);
    UndoLike {
        _context: build_default_context(),
        activity_type: UNDO.to_string(),
        id: activity_id,
        actor: actor_id,
        object: object_id,
        to: primary_audience,
        cc: secondary_audience,
    }
}

pub async fn prepare_undo_like(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    sender: &UserAccountDetailed,
    post: &PostDetailed,
    reaction_id: Uuid,
    reaction_has_deprecated_ap_id: bool,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let recipients = get_like_recipients(
        db_client,
        instance.uri_str(),
        post,
    ).await?;
    let authority = Authority::from(instance);
    let activity = build_undo_like(
        &authority,
        &sender.profile,
        post,
        reaction_id,
        reaction_has_deprecated_ap_id,
    );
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
    use mitra_utils::id::generate_ulid;
    use super::*;

    const INSTANCE_URI: &str = "https://example.com";

    #[test]
    fn test_build_undo_like() {
        let authority = Authority::server_unchecked(INSTANCE_URI);
        let author = DbActorProfile::default();
        let post_author_id = "https://example.com/users/test";
        let post_id = "https://example.com/objects/123";
        let post_author = DbActorProfile::remote_for_test("test", post_author_id);
        let post = PostDetailed::remote_for_test(&post_author, post_id);
        let reaction_id = generate_ulid();
        let activity = build_undo_like(
            &authority,
            &author,
            &post,
            reaction_id,
            true, // legacy activity ID
        );
        assert_eq!(
            activity.id,
            format!("{}/activities/undo/{}", INSTANCE_URI, reaction_id),
        );
        assert_eq!(
            activity.actor,
            format!("{}/users/{}", INSTANCE_URI, author.username),
        );
        assert_eq!(
            activity.object,
            format!("{}/objects/{}", INSTANCE_URI, reaction_id),
        );
        assert_eq!(activity.to, vec![post_author_id]);
        assert_eq!(activity.cc.is_empty(), true);

        let activity = build_undo_like(
            &authority,
            &author,
            &post,
            reaction_id,
            false, // no legacy activity ID
        );
        assert_eq!(
            activity.object,
            format!("{}/activities/like/{}", INSTANCE_URI, reaction_id),
        );
    }
}
