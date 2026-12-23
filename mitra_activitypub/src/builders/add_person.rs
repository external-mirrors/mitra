use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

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
        local_agreement_id,
        LocalActorCollection,
    },
    queues::OutgoingActivityJobData,
    vocabulary::ADD,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddPerson {
    #[serde(rename = "@context")]
    _context: Context,

    #[serde(rename = "type")]
    activity_type: String,

    actor: String,
    id: String,
    object: String,
    target: String,

    start_time: Option<DateTime<Utc>>,
    end_time: DateTime<Utc>,
    // 'context' is not when subscription status is granted manually
    context: Option<String>,

    to: Vec<String>,
}

fn build_add_person(
    instance_uri: &str,
    sender_username: &str,
    person_id: &str,
    collection: LocalActorCollection,
    end_time: DateTime<Utc>,
    maybe_invoice_id: Option<Uuid>,
) -> AddPerson {
    let actor_id = local_actor_id(instance_uri, sender_username);
    let activity_id = local_activity_id(instance_uri, ADD, generate_ulid());
    let collection_id = collection.of(&actor_id);
    let maybe_context_id = maybe_invoice_id
        .map(|id| local_agreement_id(instance_uri, id));
    AddPerson {
        _context: build_default_context(),
        id: activity_id,
        activity_type: ADD.to_string(),
        actor: actor_id,
        object: person_id.to_string(),
        target: collection_id,
        start_time: None,
        end_time: end_time,
        context: maybe_context_id,
        to: vec![person_id.to_string()],
    }
}

async fn prepare_add_person(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    sender: &UserAccountDetailed,
    person: &DbActor,
    collection: LocalActorCollection,
    end_time: DateTime<Utc>,
    maybe_invoice_id: Option<Uuid>,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    let authority = Authority::from(instance);
    let activity = build_add_person(
        instance.uri_str(),
        &sender.profile.username,
        &person.id,
        collection,
        end_time,
        maybe_invoice_id,
    );
    let recipients = Recipient::for_inbox(person);
    OutgoingActivityJobData::new_outbox(
        &authority,
        db_client,
        sender,
        activity,
        recipients,
    ).await
}

pub async fn prepare_add_subscriber(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    subscription_sender: &DbActor,
    subscription_recipient: &UserAccountDetailed,
    subscription_expires_at: DateTime<Utc>,
    maybe_invoice_id: Option<Uuid>,
) -> Result<OutgoingActivityJobData, DatabaseError> {
    prepare_add_person(
        db_client,
        instance,
        subscription_recipient,
        subscription_sender,
        LocalActorCollection::Subscribers,
        subscription_expires_at,
        maybe_invoice_id,
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE_URI: &str = "https://social.example";

    #[test]
    fn test_build_add_person() {
        let sender_username = "local";
        let person_id = "https://remote.example/actor/test";
        let collection = LocalActorCollection::Subscribers;
        let invoice_id = generate_ulid();
        let subscription_expires_at = Utc::now();
        let activity = build_add_person(
            INSTANCE_URI,
            sender_username,
            person_id,
            collection,
            subscription_expires_at,
            Some(invoice_id),
        );

        assert_eq!(activity.activity_type, "Add");
        assert_eq!(
            activity.actor,
            format!("{}/users/{}", INSTANCE_URI, sender_username),
        );
        assert_eq!(activity.object, person_id);
        assert_eq!(
            activity.target,
            format!("{}/users/{}/subscribers", INSTANCE_URI, sender_username),
        );
        assert_eq!(
            activity.context.as_ref().unwrap(),
            &format!("{}/objects/agreements/{}", INSTANCE_URI, invoice_id),
        );
        assert_eq!(activity.start_time.is_none(), true);
        assert_eq!(activity.end_time, subscription_expires_at);
        assert_eq!(activity.to[0], person_id);
    }
}
