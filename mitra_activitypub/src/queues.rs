use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use apx_sdk::{
    core::url::canonical::CanonicalUri,
    fetch::FetchError,
};
use chrono::{TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_config::Config;
use mitra_models::{
    accounts::types::{ManagedAccount, NomadicAccountDetailed},
    activitypub::queries::{
        save_activity,
        add_object_to_collection,
    },
    background_jobs::{
        queries::{
            enqueue_job,
            get_job_batch,
            delete_job_from_queue,
        },
        types::JobType,
    },
    database::{
        db_client_await,
        get_database_client,
        DatabaseClient,
        DatabaseConnectionPool,
        DatabaseError,
        DatabaseTypeError,
    },
    filter_rules::types::FilterAction,
    profiles::queries::{
        delete_profile,
        get_remote_profile_by_actor_id,
        set_reachability_status,
    },
    profiles::types::DbActor,
};

use crate::{
    actors::builders::local_actor_data,
    authority::Authority,
    deliverer::{
        deliver_activity_worker,
        sign_activity,
        Recipient,
        Sender,
    },
    errors::HandlerError,
    filter::FederationFilter,
    forwarder::EndpointType,
    handlers::activity::handle_activity,
    identifiers::canonicalize_id,
    importers::{
        import_affiliations,
        import_featured,
        import_from_outbox,
        import_replies,
        is_actor_importer_error,
        ApClient,
    },
    utils::{
        db_url_to_http_url,
        parse_http_url_from_db,
        parse_id_from_db,
    },
};

const JOB_TIMEOUT: u32 = 3600; // 1 hour

#[derive(Deserialize, Serialize)]
pub struct IncomingActivityJobData {
    activity: JsonValue,
    recipient_id: Option<String>, // only when delivered to inbox
    sender_id: Option<String>, // only when delivered to inbox
    is_authenticated: bool,
    failure_count: u32,
}

impl IncomingActivityJobData {
    pub fn new(
        activity: &JsonValue,
        maybe_delivery: Option<(&str, &str)>,
        is_authenticated: bool,
    ) -> Self {
        Self {
            activity: activity.clone(),
            recipient_id: maybe_delivery
                .map(|(recipient_id, _)| recipient_id.to_owned()),
            sender_id: maybe_delivery
                .map(|(_, sender_id)| sender_id.to_owned()),
            is_authenticated,
            failure_count: 0,
        }
    }

    pub async fn into_job(
        self,
        db_client: &impl DatabaseClient,
        delay: u32,
    ) -> Result<(), DatabaseError> {
        let job_data = serde_json::to_value(self)
            .expect("activity should be serializable");
        let scheduled_for = Utc::now() + TimeDelta::seconds(delay.into());
        enqueue_job(
            db_client,
            JobType::IncomingActivity,
            &job_data,
            scheduled_for,
        ).await?;
        Ok(())
    }
}

const INCOMING_QUEUE_RETRIES_MAX: u32 = 2;

const fn incoming_queue_backoff(_failure_count: u32) -> u32 {
    // Constant, 10 minutes
    60 * 10
}

pub async fn process_queued_incoming_activities(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
) -> Result<(), DatabaseError> {
    let batch = get_job_batch(
        db_client_await!(db_pool),
        JobType::IncomingActivity,
        config.federation.inbox_queue_batch_size,
        JOB_TIMEOUT,
    ).await?;
    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    for job in batch {
        let mut job_data: IncomingActivityJobData =
            serde_json::from_value(job.job_data)
                .map_err(|_| DatabaseTypeError)?;
        let duration_max =
            Duration::from_secs((JOB_TIMEOUT / 6).into());
        let handler_future = handle_activity(
            config,
            &ap_client,
            db_pool,
            &job_data.activity,
            job_data.is_authenticated,
            job_data.recipient_id.as_deref(),
            job_data.sender_id.as_deref(),
        );
        let handler_result = match tokio::time::timeout(
            duration_max,
            handler_future,
        ).await {
            Ok(result) => result,
            Err(_) => {
                log::error!(
                    "failed to process activity (timeout): {}",
                    job_data.activity,
                );
                let db_client = &**get_database_client(db_pool).await?;
                delete_job_from_queue(db_client, job.id).await?;
                continue;
            },
        };
        let db_client = &**get_database_client(db_pool).await?;
        if let Err(error) = handler_result {
            if !matches!(
                error,
                HandlerError::FetchError(FetchError::RequestError(_))
            ) {
                // Error is not retriable
                log::warn!(
                    "failed to process activity ({}): {}",
                    error,
                    job_data.activity,
                );
                delete_job_from_queue(db_client, job.id).await?;
                continue;
            };
            job_data.failure_count += 1;
            log::warn!(
                "failed to process activity ({}) (attempt #{}): {}",
                error,
                job_data.failure_count,
                job_data.activity,
            );
            if job_data.failure_count <= INCOMING_QUEUE_RETRIES_MAX {
                // Re-queue
                let retry_after = incoming_queue_backoff(job_data.failure_count);
                job_data.into_job(db_client, retry_after).await?;
                log::info!("activity re-queued");
            };
        };
        delete_job_from_queue(db_client, job.id).await?;
    };
    Ok(())
}

#[derive(Deserialize, Serialize)]
pub struct OutgoingActivityJobData {
    pub activity: JsonValue,
    pub sender: Sender,
    pub recipients: Vec<Recipient>,
    pub failure_count: u32,
}

impl OutgoingActivityJobData {
    fn sort_recipients(mut recipients: Vec<Recipient>) -> Vec<Recipient> {
        // De-duplicate recipients.
        // Keys are inboxes, not actor IDs, because one actor
        // can have multiple inboxes.
        recipients.sort_by_key(|recipient| {
            (recipient.inbox.clone(), !recipient.is_primary)
        });
        recipients.dedup_by_key(|recipient| recipient.inbox.clone());
        // Sort recipients
        recipients.sort_by_key(|recipient| {
            // Primary recipients are first
            (!recipient.is_primary, recipient.inbox.clone())
        });
        recipients
    }

    fn new(
        authority: &Authority,
        sender: &impl ManagedAccount,
        activity: impl Serialize,
        recipients: Vec<Recipient>,
    ) -> Self {
        let recipients = Self::sort_recipients(recipients);
        let activity = serde_json::to_value(activity)
            .expect("activity should be serializable");
        let sender = Sender::from_account(authority, sender);
        let activity_signed = sign_activity(
            &sender,
            activity,
        ).expect("activity should be valid");
        Self {
            activity: activity_signed,
            sender: sender,
            recipients: recipients,
            failure_count: 0,
        }
    }

    pub(super) async fn new_outbox(
        authority: &Authority,
        db_client: &impl DatabaseClient,
        sender: &impl ManagedAccount,
        activity: impl Serialize,
        recipients: Vec<Recipient>,
    ) -> Result<Self, DatabaseError> {
        let job = Self::new(authority, sender, activity, recipients);
        job.add_activity_to_outbox(authority, db_client, sender).await?;
        Ok(job)
    }

    pub fn new_forwarded(
        instance_uri: &str,
        sender: &NomadicAccountDetailed,
        activity: &JsonValue,
        recipients_actors: Vec<DbActor>,
        endpoint_type: EndpointType,
    ) -> Option<Self> {
        // Deliver to recipients
        let mut recipients = vec![];
        for recipient in recipients_actors {
            assert!(matches!(endpoint_type, EndpointType::Outbox));
            recipients.extend(Recipient::for_inbox(&recipient));
        };
        // Deliver to actor's clones
        let actor_data = sender.profile.expect_actor_data();
        for gateway_url in &actor_data.gateways {
            if gateway_url == instance_uri {
                // Already cached
                continue;
            };
            let collection_id = match endpoint_type {
                EndpointType::Inbox => &actor_data.inbox,
                EndpointType::Outbox => &actor_data.outbox,
            };
            let http_endpoint = db_url_to_http_url(collection_id, gateway_url)
                .expect("collection ID should be valid");
            let recipient = Recipient::new(&actor_data.id, &http_endpoint);
            recipients.push(recipient);
        };
        let recipients = Self::sort_recipients(recipients);
        let sender = Sender::from_nomadic_account(instance_uri, sender)?;
        let job_data = Self {
            activity: activity.clone(),
            sender: sender,
            recipients: recipients,
            failure_count: 0,
        };
        Some(job_data)
    }

    pub fn activity(&self) -> &JsonValue {
        &self.activity
    }

    async fn save_activity(
        &self,
        db_client: &impl DatabaseClient,
    ) -> Result<CanonicalUri, DatabaseError> {
        // Activity ID should be present
        let activity_id = self.activity["id"].as_str()
            .ok_or(DatabaseTypeError)?;
        let canonical_activity_id = canonicalize_id(activity_id)
            .map_err(|_| DatabaseTypeError)?;
        save_activity(
            db_client,
            &canonical_activity_id,
            &self.activity,
        ).await?;
        #[cfg(feature = "mini")]
        {
            use apx_sdk::{
                core::{
                    did_key::DidKey,
                    url::canonical::CanonicalUri,
                },
                utils::CoreType,
            };
            use crate::{
                identifiers::LocalActorCollection,
                importers::get_managed_account_by_actor_id,
                ownership::get_owner,
            };
            let actor_id = get_owner(&self.activity, CoreType::Activity)
                .map_err(|_| DatabaseTypeError)?;
            let canonical_actor_id = canonicalize_id(&actor_id)
                .map_err(|_| DatabaseTypeError)?;
            // The authority is known because it is a local actor
            let authority = {
                let CanonicalUri::Ap(ref ap_actor_id) = canonical_actor_id else {
                    unreachable!();
                };
                let authority_public_key = ap_actor_id
                    .authority()
                    .to_string()
                    .parse::<DidKey>()
                    .expect("did:key should be valid")
                    .try_ed25519_key()
                    .expect("did:key should be valid");
                Authority::public_key(authority_public_key)
            };
            match get_managed_account_by_actor_id(
                db_client,
                &authority,
                &canonical_actor_id,
            ).await {
                Ok(sender) => {
                    let canonical_outbox =
                        LocalActorCollection::Outbox.of(&canonical_actor_id.to_string());
                    add_object_to_collection(
                        db_client,
                        sender.id(),
                        &canonical_outbox,
                        &canonical_activity_id.to_string(),
                    ).await?;
                },
                Err(DatabaseError::NotFound(_)) => {
                    // Delete(Actor) activity
                    log::warn!("outbox doesn't exist");
                },
                Err(other_error) => return Err(other_error),
            };
        };
        Ok(canonical_activity_id)
    }

    async fn add_activity_to_outbox(
        &self,
        authority: &Authority,
        db_client: &impl DatabaseClient,
        account: &impl ManagedAccount,
    ) -> Result<(), DatabaseError> {
        let activity_id = self.save_activity(db_client).await?;
        let actor_data = local_actor_data(authority.root(), account.profile());
        add_object_to_collection(
            db_client,
            account.id(),
            &actor_data.outbox,
            &activity_id.to_string(),
        ).await?;
        Ok(())
    }

    pub async fn into_job(
        self,
        db_client: &impl DatabaseClient,
        delay: u32,
    ) -> Result<Uuid, DatabaseError> {
        let job_data = serde_json::to_value(self)
            .expect("activity should be serializable");
        let scheduled_for = Utc::now() + TimeDelta::seconds(delay.into());
        let job_id = enqueue_job(
            db_client,
            JobType::OutgoingActivity,
            &job_data,
            scheduled_for,
        ).await?;
        Ok(job_id)
    }

    pub async fn enqueue(
        self,
        db_client: &impl DatabaseClient,
    ) -> Result<(), DatabaseError> {
        self.into_job(db_client, 0).await?;
        Ok(())
    }
}

const OUTGOING_QUEUE_BATCH_SIZE: u32 = 1;
const OUTGOING_QUEUE_RETRIES_MAX: u32 = 3;
const OUTGOING_QUEUE_UNREACHABLE_NORETRY: i64 = 3600 * 24 * 30; // 30 days

// 10 mins, 55 mins, 8.4 hours
pub fn outgoing_queue_backoff(failure_count: u32) -> u32 {
    debug_assert!(failure_count > 0);
    30 * (10_u32.pow(failure_count) + 10)
}

async fn delete_gone_actors(
    db_client: &mut impl DatabaseClient,
    gone_actors: &[String],
) -> Result<(), DatabaseError> {
    // The number of gone actors is expected to be small
    for actor_id in gone_actors {
        match get_remote_profile_by_actor_id(
            db_client,
            actor_id,
        ).await {
            Ok(profile) => {
                if profile.has_account() {
                    // Do not delete if actor has a local account
                    continue;
                };
                let deletion_queue = delete_profile(db_client, profile.id).await?;
                deletion_queue.into_job(db_client).await?;
                log::warn!("deleted profile {profile} (410 Gone)");
            },
            Err(DatabaseError::NotFound(_)) => {
                // Profile was deleted while the delivery was being processed
                continue;
            },
            Err(other_error) => return Err(other_error),
        };
    };
    Ok(())
}

pub async fn process_queued_outgoing_activities(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
) -> Result<(), DatabaseError> {
    let filter = FederationFilter::init_with_pool(db_pool).await?;
    let batch = get_job_batch(
        db_client_await!(db_pool),
        JobType::OutgoingActivity,
        OUTGOING_QUEUE_BATCH_SIZE,
        JOB_TIMEOUT,
    ).await?;
    let instance = config.instance();
    for job in batch {
        let mut job_data: OutgoingActivityJobData =
            serde_json::from_value(job.job_data)
                .map_err(|_| DatabaseTypeError)?;
        let mut recipients = job_data.recipients;

        let activity_id = job_data.activity["id"].as_str()
            .ok_or(DatabaseTypeError)?;
        let canonical_activity_id = canonicalize_id(activity_id)
            .map_err(|_| DatabaseTypeError)?;
        #[cfg(not(feature = "mini"))]
        for recipient in recipients.iter_mut() {
            let recipient_id = parse_id_from_db(&recipient.id)?;
            if recipient_id.origin() == instance.uri().origin() {
                // Recipient is a managed account
                // TODO: add to inbox collection?
                recipient.is_delivered = true;
                continue;
            };
            let recipient_inbox = parse_http_url_from_db(&recipient.inbox)
                .expect("actor inbox URL should be valid");
            let is_local = recipient_inbox.origin() == instance.uri().origin();
            // If a portable actor has a local account,
            // activity will be simply added to its inbox
            // TODO: FEP-EF61: bulk add
            if is_local && !recipient.is_delivered {
                let db_client = &**get_database_client(db_pool).await?;
                let profile = match get_remote_profile_by_actor_id(
                    db_client,
                    &recipient.id,
                ).await {
                    Ok(profile) => profile,
                    // Recipient was deleted
                    Err(DatabaseError::NotFound(_)) => continue,
                    Err(other_error) => return Err(other_error),
                };
                if profile.has_portable_account() {
                    add_object_to_collection(
                        db_client,
                        profile.id,
                        &profile.expect_actor_data().inbox,
                        &canonical_activity_id.to_string(),
                    ).await?;
                    log::info!("added activity to inbox collection");
                } else {
                    log::warn!("local inbox doesn't exist: {}", recipient.inbox);
                };
                recipient.is_delivered = true;
            };
        };

        if job_data.failure_count == 0
            && recipients.iter().all(|recipient| recipient.is_delivered)
        {
            log::info!(
                "delivery has no remote recipients ({} local): {}",
                recipients.len(),
                canonical_activity_id,
            );
            let db_client = &**get_database_client(db_pool).await?;
            delete_job_from_queue(db_client, job.id).await?;
            continue;
        };

        if !instance.federation.enabled {
            log::info!(
                "(private mode) not delivering activity to {} inboxes: {}",
                recipients.len(),
                job_data.activity,
            );
            let db_client = &**get_database_client(db_pool).await?;
            delete_job_from_queue(db_client, job.id).await?;
            continue;
        };
        log::info!(
            "delivering activity to {} inboxes (attempt #{}): {}",
            recipients.len(),
            job_data.failure_count + 1,
            job_data.activity,
        );

        for recipient in recipients.iter_mut() {
            if !recipient.is_finished() {
                let recipient_hostname =
                    parse_http_url_from_db(&recipient.inbox)?.hostname();
                if filter.is_action_required(
                    recipient_hostname.as_str(),
                    FilterAction::Reject,
                ) {
                    log::warn!("delivery blocked: {}", recipient.inbox);
                    recipient.is_unreachable = true;
                };
            };
        };

        let start_time = Instant::now();
        let worker_result = deliver_activity_worker(
            instance.clone(),
            job_data.sender.clone(),
            job_data.activity.clone(),
            &mut recipients,
        ).await;

        let db_client = &mut **get_database_client(db_pool).await?;
        match worker_result {
            Ok(_) => (),
            Err(error) => {
                // Unexpected error
                log::error!("{}", error);
                delete_job_from_queue(db_client, job.id).await?;
                continue;
            },
        };
        log::info!(
            "delivery job (attempt #{}): {:.2?}, {} delivered, {} errors, {} skipped",
            job_data.failure_count + 1,
            start_time.elapsed(),
            recipients.iter().filter(|item| item.is_delivered).count(),
            recipients.iter()
                .filter(|item| !item.is_delivered && !item.is_unreachable)
                .count(),
            recipients.iter()
                .filter(|item| !item.is_delivered && item.is_unreachable)
                .count(),
        );
        if job_data.failure_count == 0 {
            // Mark unreachable recipients after first attempt
            // TODO: O(1)
            for recipient in recipients.iter_mut() {
                if !recipient.is_delivered {
                    if recipient.is_gone {
                        // Don't retry if recipient is gone
                        recipient.is_unreachable = true;
                        continue;
                    };
                    let profile = match get_remote_profile_by_actor_id(
                        db_client,
                        &recipient.id,
                    ).await {
                        Ok(profile) => profile,
                        Err(DatabaseError::NotFound(_)) => {
                            // Recipient was deleted
                            recipient.is_unreachable = true;
                            continue;
                        },
                        Err(other_error) => return Err(other_error),
                    };
                    if let Some(unreachable_since) = profile.unreachable_since {
                        let noretry_after = unreachable_since +
                            TimeDelta::seconds(OUTGOING_QUEUE_UNREACHABLE_NORETRY);
                        if noretry_after < Utc::now() {
                            recipient.is_unreachable = true;
                        };
                    };
                };
            };
        };
        if recipients.iter().any(|recipient| !recipient.is_finished()) &&
            job_data.failure_count < OUTGOING_QUEUE_RETRIES_MAX
        {
            job_data.failure_count += 1;
            // Re-queue if some deliveries are not successful
            job_data.recipients = recipients;
            let retry_after = outgoing_queue_backoff(job_data.failure_count);
            let job_id = job_data.into_job(db_client, retry_after).await?;
            log::info!("delivery job re-queued (ID: {job_id})");
        } else {
            // Update reachability statuses if all deliveries are successful
            // or if retry limit is reached
            // TODO: track reachability status of servers, not actors
            let mut gone = vec![];
            let statuses = recipients
                .into_iter()
                // Group by actor ID (could have many inboxes)
                .fold(BTreeMap::new(), |mut map: BTreeMap<_, Vec<_>>, recipient| {
                    let inboxes = map.entry(recipient.id.clone()).or_insert(vec![]);
                    inboxes.push(recipient);
                    map
                })
                .into_iter()
                .inspect(|(actor_id, inboxes)| {
                    if inboxes.iter().all(|inbox| inbox.is_gone) {
                        gone.push(actor_id.clone());
                    };
                })
                .map(|(actor_id, inboxes)| {
                    // Single successful delivery is enough
                    let is_reachable = inboxes.iter()
                        .any(|inbox| inbox.is_delivered);
                    (actor_id, !is_reachable)
                })
                .collect();
            set_reachability_status(db_client, statuses).await?;
            log::info!("reachability statuses updated");
            delete_gone_actors(db_client, &gone).await?;
        };
        delete_job_from_queue(db_client, job.id).await?;
    };
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum FetcherJobData {
    Outbox { actor_id: String },
    Featured { actor_id: String },
    Context {
        object_id: String,
        #[serde(default)]
        use_context: bool,
    },
    Affiliations { actor_id: String },
}

impl FetcherJobData {
    pub async fn into_job(
        self,
        db_client: &impl DatabaseClient,
    ) -> Result<(), DatabaseError> {
        let job_data = serde_json::to_value(self)
            .expect("job data should be serializable");
        let scheduled_for = Utc::now(); // run immediately
        enqueue_job(
            db_client,
            JobType::Fetcher,
            &job_data,
            scheduled_for,
        ).await?;
        Ok(())
    }
}

pub async fn fetcher_queue_executor(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
) -> Result<(), DatabaseError> {
    const BATCH_SIZE: u32 = 1;
    // Re-queue running (failed) jobs after 1 hour
    const JOB_TIMEOUT: u32 = 3600;
    const COLLECTION_LIMIT: usize = 20;
    let batch = get_job_batch(
        db_client_await!(db_pool),
        JobType::Fetcher,
        BATCH_SIZE,
        JOB_TIMEOUT,
    ).await?;
    for job in batch {
        let job_data: FetcherJobData =
            serde_json::from_value(job.job_data)
                .map_err(|_| DatabaseTypeError)?;
        let result = match job_data {
            FetcherJobData::Outbox { actor_id } => {
                import_from_outbox(
                    config,
                    db_pool,
                    &actor_id,
                    COLLECTION_LIMIT,
                ).await
            },
            FetcherJobData::Featured { actor_id } => {
                import_featured(
                    config,
                    db_pool,
                    &actor_id,
                    COLLECTION_LIMIT,
                ).await
            },
            FetcherJobData::Context { object_id, use_context } => {
                import_replies(
                    config,
                    db_pool,
                    &object_id,
                    use_context,
                    COLLECTION_LIMIT,
                ).await
            },
            FetcherJobData::Affiliations { actor_id } => {
                // TODO: always fetch the entire collection
                const LIMIT: usize = 100;
                import_affiliations(
                    config,
                    db_pool,
                    &actor_id,
                    LIMIT,
                ).await
            },
        };
        result.unwrap_or_else(|error| {
            let level = if is_actor_importer_error(&error) {
                log::Level::Warn
            } else {
                log::Level::Error
            };
            log::log!(level, "background fetcher: {}", error);
        });
        let db_client = &**get_database_client(db_pool).await?;
        delete_job_from_queue(db_client, job.id).await?;
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use mitra_models::accounts::types::User;
    use super::*;

    #[test]
    fn test_outgoing_queue_backoff() {
        assert_eq!(outgoing_queue_backoff(1), 600);
        assert_eq!(outgoing_queue_backoff(2), 3300);
    }

    #[test]
    fn test_outgoing_queue_sort_recipients() {
        let authority = Authority::server_unchecked("https://local.example");
        let sender = User::default();
        let activity = json!({});
        let recipient_1 =
            Recipient::new("https://b.example/actor", "https://b.example/inbox");
        let recipient_2 =
            Recipient::new("https://a.example/actor", "https://a.example/inbox");
        let recipient_3 =
            Recipient::new("https://c.example/actor", "https://c.example/inbox");
        let recipient_4 =
            Recipient::new("https://d.example/actor", "https://d.example/inbox");
        let recipients = vec![
            recipient_3,
            recipient_1,
            recipient_2.clone(),
            {
                let mut recipient = recipient_2;
                recipient.is_primary = true;
                recipient
            },
            {
                let mut recipient = recipient_4;
                recipient.is_primary = true;
                recipient
            },
        ];
        let job_data = OutgoingActivityJobData::new(
            &authority,
            &sender,
            activity,
            recipients,
        );
        assert_eq!(job_data.recipients.len(), 4);
        assert_eq!(job_data.recipients[0].id, "https://a.example/actor");
        assert_eq!(job_data.recipients[0].is_primary, true);
        assert_eq!(job_data.recipients[1].id, "https://d.example/actor");
        assert_eq!(job_data.recipients[1].is_primary, true);
        assert_eq!(job_data.recipients[2].id, "https://b.example/actor");
        assert_eq!(job_data.recipients[2].is_primary, false);
        assert_eq!(job_data.recipients[3].id, "https://c.example/actor");
        assert_eq!(job_data.recipients[3].is_primary, false);
    }
}
