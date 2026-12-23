use serde::Serialize;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    posts::types::PostDetailed,
};
use mitra_services::media::MediaServer;
use mitra_utils::id::generate_ulid;

use crate::{
    authority::Authority,
    contexts::{build_default_context, Context},
    identifiers::local_activity_id_unified,
    queues::OutgoingActivityJobData,
    vocabulary::UPDATE,
};

use super::note::{build_note, get_note_recipients, Note};

#[derive(Serialize)]
struct UpdateNote {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    id: String,
    actor: String,
    object: Note,

    to: Vec<String>,
    cc: Vec<String>,
}

fn build_update_note(
    authority: &Authority,
    instance_webfinger_hostname: &str,
    media_server: &MediaServer,
    post: &PostDetailed,
) -> UpdateNote {
    let object = build_note(
        instance_webfinger_hostname,
        authority,
        media_server,
        post,
        false, // no context
    );
    let primary_audience = object.to.clone();
    let secondary_audience = object.cc.clone();
    // Update(Note) is idempotent so its ID can be random
    let activity_id = local_activity_id_unified(
        authority,
        UPDATE,
        generate_ulid(),
    );
    UpdateNote {
        _context: build_default_context(),
        activity_type: UPDATE.to_string(),
        id: activity_id,
        actor: object.attributed_to.clone(),
        object: object,
        to: primary_audience,
        cc: secondary_audience,
    }
}

pub async fn prepare_update_note(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    media_server: &MediaServer,
    author: &UserAccountDetailed,
    post: &PostDetailed,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    assert_eq!(author.id, post.author.id);
    let authority = Authority::from(instance);
    let activity = build_update_note(
        &authority,
        &instance.webfinger_hostname(),
        media_server,
        post,
    );
    #[cfg(not(feature = "mini"))]
    let recipients = get_note_recipients(db_client, post).await?;
    #[cfg(feature = "mini")]
    let recipients = crate::c2s::audience::get_recipients(&instance, author);
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        author,
        activity,
        recipients,
    ).await
}

#[cfg(test)]
mod tests {
    use apx_sdk::constants::AP_PUBLIC;
    use chrono::Utc;
    use mitra_models::{
        posts::types::RelatedPosts,
        profiles::types::DbActorProfile,
    };
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";
    const INSTANCE_HOSTNAME: &str = "social.example";

    #[test]
    fn test_build_update_note() {
        let authority = Authority::server_unchecked(INSTANCE_URI);
        let media_server = MediaServer::for_test(INSTANCE_URI);
        let author_username = "author";
        let author = DbActorProfile::local_for_test(author_username);
        let post = PostDetailed {
            author,
            updated_at: Some(Utc::now()),
            related_posts: Some(RelatedPosts::default()),
            ..Default::default()
        };
        let activity = build_update_note(
            &authority,
            INSTANCE_HOSTNAME,
            &media_server,
            &post,
        );

        assert_eq!(activity.id.starts_with(INSTANCE_URI), true);
        assert_eq!(activity.activity_type, UPDATE);
        assert_eq!(
            activity.actor,
            format!("{}/users/{}", INSTANCE_URI, author_username),
        );
        assert_eq!(activity.to, vec![AP_PUBLIC]);
        assert_eq!(activity.object._context, None);
        assert_eq!(activity.object.attributed_to, activity.actor);
        assert_eq!(activity.object.to, activity.to);
        assert_eq!(activity.object.cc, activity.cc);
        assert_eq!(activity.object.updated, post.updated_at);
    }
}
