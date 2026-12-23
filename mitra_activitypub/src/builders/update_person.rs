use apx_sdk::{
    constants::AP_PUBLIC,
    core::{
        crypto::common::KeySerializationError,
    },
};
use serde::Serialize;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::ManagedAccount,
    database::{DatabaseClient, DatabaseError},
    profiles::helpers::find_declared_aliases,
    relationships::queries::get_followers,
};
use mitra_services::media::MediaServer;
use mitra_utils::id::generate_ulid;

use crate::{
    actors::builders::{build_local_actor, Actor},
    authority::Authority,
    contexts::{build_default_context, Context},
    deliverer::Recipient,
    identifiers::{
        local_activity_id_unified,
        LocalActorCollection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::UPDATE,
};

#[derive(Serialize)]
pub struct UpdatePerson {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    id: String,
    actor: String,
    object: Actor,

    to: Vec<String>,
    cc: Vec<String>,
}

pub fn build_update_person(
    authority: &Authority,
    media_server: &MediaServer,
    account: &impl ManagedAccount,
) -> Result<UpdatePerson, KeySerializationError> {
    let actor = build_local_actor(
        authority,
        media_server,
        account,
    )?;
    let followers = LocalActorCollection::Followers.of(&actor.id);
    // Update(Person) is idempotent so its ID can be random
    let activity_id = local_activity_id_unified(
        authority,
        UPDATE,
        generate_ulid(),
    );
    let activity = UpdatePerson {
        _context: build_default_context(),
        activity_type: UPDATE.to_string(),
        id: activity_id,
        actor: actor.id.clone(),
        object: actor,
        to: vec![AP_PUBLIC.to_string()],
        cc: vec![followers],
    };
    Ok(activity)
}

async fn get_update_person_recipients(
    db_client: &impl DatabaseClient,
    account: &impl ManagedAccount,
) -> Result<Vec<Recipient>, DatabaseError> {
    let followers = get_followers(db_client, account.id()).await?;
    let mut recipients = vec![];
    for profile in followers {
        if let Some(remote_actor) = profile.actor_json {
            recipients.extend(Recipient::for_inbox(&remote_actor));
        };
    };
    // Remote aliases
    let aliases = find_declared_aliases(db_client, account.profile()).await?;
    for (_, maybe_profile) in aliases {
        let maybe_remote_actor = maybe_profile
            .and_then(|profile| profile.actor_json);
        if let Some(remote_actor) = maybe_remote_actor {
            recipients.extend(Recipient::for_inbox(&remote_actor));
        };
    };
    Ok(recipients)
}

pub async fn prepare_update_person(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    media_server: &MediaServer,
    account: &impl ManagedAccount,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let authority = Authority::from(instance);
    let activity = build_update_person(
        &authority,
        media_server,
        account,
    ).map_err(|_| DatabaseError::type_error())?;
    let recipients = get_update_person_recipients(db_client, account).await?;
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        account,
        activity,
        recipients,
    ).await
}

#[cfg(test)]
mod tests {
    use apx_sdk::core::url::http_uri::HttpUri;
    use mitra_models::{
        accounts::types::UserAccountDetailed,
        profiles::types::DbActorProfile,
    };
    use super::*;

    const INSTANCE_URI: &str = "https://example.com";

    #[test]
    fn test_build_update_person() {
        let instance_uri = HttpUri::parse(INSTANCE_URI).unwrap();
        let authority = Authority::server(&instance_uri);
        let media_server = MediaServer::for_test(instance_uri.as_str());
        let user = UserAccountDetailed {
            profile: DbActorProfile::local_for_test("testuser"),
            ..Default::default()
        };
        let activity = build_update_person(
            &authority,
            &media_server,
            &user,
        ).unwrap();
        assert_eq!(activity.actor, activity.object.id);
        assert_eq!(
            activity.object.id,
            format!("{}/users/testuser", instance_uri),
        );
        assert_eq!(activity.to, vec![AP_PUBLIC.to_string()]);
        assert_eq!(
            activity.cc,
            vec![format!("{}/users/testuser/followers", instance_uri)],
        );
    }
}
