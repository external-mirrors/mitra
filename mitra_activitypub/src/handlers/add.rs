use apx_sdk::{
    core::url::canonical::NonCanonicalUri,
    deserialization::deserialize_into_object_id,
    utils::{is_activity, CoreType},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value as JsonValue};

use mitra_adapters::payments::subscriptions::create_or_update_subscription;
use mitra_config::Config;
use mitra_models::{
    database::{
        db_client_await,
        get_database_client,
        DatabaseConnectionPool,
        DatabaseError,
    },
    groups::helpers::{add_group_admin, can_add_remove_admins},
    invoices::queries::{
        get_remote_invoice_by_object_id,
        set_invoice_status,
    },
    invoices::types::InvoiceStatus,
    posts::queries::{
        get_remote_post_by_object_id,
        set_pinned_flag,
    },
    profiles::queries::get_remote_profile_by_actor_id,
    relationships::queries::subscribe_opt,
};
use mitra_validators::errors::ValidationError;

use crate::{
    adapters::users::get_actor_data,
    authentication::verify_signed_object,
    authority::Authority,
    identifiers::canonicalize_id,
    importers::{
        get_user_by_actor_id,
        ActorIdResolver,
        ApClient,
    },
    ownership::{is_local_origin, is_same_origin, get_object_id, verify_activity_owner},
    vocabulary::{CREATE, DELETE, DISLIKE, EMOJI_REACT, LIKE, UPDATE},
};

use super::{
    create::handle_create,
    delete::handle_delete,
    like::handle_like,
    update::handle_update,
    Descriptor,
    HandlerResult,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Add {
    actor: String,

    #[serde(deserialize_with = "deserialize_into_object_id")]
    object: String,
    #[serde(deserialize_with = "deserialize_into_object_id")]
    target: String,

    end_time: Option<DateTime<Utc>>,
    context: Option<String>,
    audience: Option<NonCanonicalUri>,
}

#[derive(Deserialize)]
struct ConversationAdd {
    #[serde(deserialize_with = "deserialize_into_object_id")]
    actor: String,

    object: JsonValue,

    #[serde(deserialize_with = "deserialize_into_object_id")]
    target: String,
}

// https://fediversity.site/help/develop/en/Containers
async fn handle_fep_171b_add(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    add: JsonValue,
) -> HandlerResult {
    let ConversationAdd {
        actor: conversation_owner,
        object: mut activity,
        target,
    } = serde_json::from_value(add)?;
    let activity_id = get_object_id(&activity)?;
    if is_local_origin(&ap_client.instance, activity_id) {
        // Ignore local activities
        return Ok(None);
    };
    // Authentication
    match verify_signed_object(
        ap_client,
        db_pool,
        &activity,
        CoreType::Activity,
        false, // fetch signer
    ).await {
        Ok(_) => (),
        Err(error) => {
            error.ignore_if_missing_or_unsupported()?;
            // Verify activity by fetching it from origin
            match ap_client.fetch_object(activity_id).await {
                Ok(activity_fetched) => {
                    log::info!("fetched activity {}", activity_id);
                    activity = activity_fetched;
                },
                Err(error) => {
                    // Wrapped activities are not always available
                    log::warn!("failed to fetch activity ({error}): {activity_id}");
                    return Ok(None);
                },
            };
        },
    };
    // Authorization
    if !is_same_origin(&conversation_owner, &target)? {
        return Err(ValidationError("actor is not allowed to modify target").into());
    };
    verify_activity_owner(&activity)?;
    if let Some(context) = activity["context"].as_str() {
        if context != target {
            log::warn!("context doesn't match Add target");
        };
    } else {
        log::warn!("'context' is missing");
    };

    let activity_type = activity["type"].as_str()
        .ok_or(ValidationError("unexpected activity structure"))?
        .to_owned();
    match activity_type.as_str() {
        CREATE => {
            handle_create(
                config,
                ap_client,
                db_pool,
                activity,
                None, // no group
                None, // no sender (spam check will not be performed)
                true, // authenticated (FEP-8b32 or fetched from origin)
            ).await?;
            Ok(Some(Descriptor::object(activity_type)))
        },
        DELETE => {
            let maybe_type = handle_delete(
                ap_client,
                db_pool,
                activity,
            ).await?;
            Ok(maybe_type.map(|_| Descriptor::object(activity_type)))
        },
        UPDATE => {
            let maybe_type = handle_update(
                ap_client,
                db_pool,
                activity,
                true, // authenticated
            ).await?;
            Ok(maybe_type.map(|_| Descriptor::object(activity_type)))
        },
        LIKE | DISLIKE | EMOJI_REACT => {
            let maybe_type = handle_like(ap_client, db_pool, activity).await?;
            Ok(maybe_type.map(|_| Descriptor::object(activity_type)))
        },
        _ => {
            log::warn!("activity is not supported: Add({activity_type})");
            Ok(None)
        },
    }
}

pub async fn handle_add(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
) -> HandlerResult {
    if is_activity(&activity["object"]) {
        return handle_fep_171b_add(config, ap_client, db_pool, activity).await;
    };
    let add: Add = serde_json::from_value(activity)?;
    let actor_profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool),
        &add.actor,
    ).await?;
    let actor = actor_profile.actor_json.as_ref()
        .expect("actor data should be present");
    if Some(add.target.clone()) == actor.subscribers {
        // Adding to subscribers
        let canonical_object_id = canonicalize_id(&add.object)?;
        let authority = Authority::from(&ap_client.instance);
        let db_client = &mut **get_database_client(db_pool).await?;
        let sender = get_user_by_actor_id(
            db_client,
            &authority,
            &canonical_object_id,
        ).await?;
        let recipient = actor_profile;
        subscribe_opt(db_client, sender.id, recipient.id).await?;

        // FEP-0837 confirmation
        let subscription_expires_at = add.end_time
            .ok_or(ValidationError("'endTime' property is missing"))?;
        match add.context {
            Some(ref agreement_id) => {
                match get_remote_invoice_by_object_id(
                    db_client,
                    agreement_id,
                ).await {
                    Ok(invoice) => {
                        // FEP-0837 confirmation
                        if invoice.sender_id != sender.id || invoice.recipient_id != recipient.id {
                            return Err(ValidationError("invalid context ID").into());
                        };
                        if invoice.invoice_status == InvoiceStatus::Completed {
                            // Activity has been already processed
                            return Ok(Some(Descriptor::target("subscribers")));
                        };
                        set_invoice_status(
                            db_client,
                            invoice.id,
                            InvoiceStatus::Completed,
                        ).await?;
                    },
                    Err(DatabaseError::NotFound(_)) => {
                        // Payment initiated via payment page (no FEP-0837)
                        log::warn!("unknown agreement");
                    },
                    Err(other_error) => return Err(other_error.into()),
                };
            },
            _ => log::warn!("no agreement"),
        };
        create_or_update_subscription(
            db_client,
            &sender.profile,
            &recipient,
            |_maybe_expires_at| subscription_expires_at,
        ).await?;
        return Ok(Some(Descriptor::target("subscribers")));
    };
    if Some(add.target.clone()) == actor.featured {
        // Add to featured
        let db_client = &**get_database_client(db_pool).await?;
        let post = match get_remote_post_by_object_id(
            db_client,
            &add.object,
        ).await {
            Ok(post) => post,
            Err(DatabaseError::NotFound(_)) => return Ok(None),
            Err(other_error) => return Err(other_error.into()),
        };
        set_pinned_flag(db_client, post.id, true).await?;
        return Ok(Some(Descriptor::target("featured")));
    };
    if let Some(audience) = add.audience {
        // FEP-1b12 `Add`
        let group = ActorIdResolver::default().resolve(
            ap_client,
            db_pool,
            &audience.to_string(),
        ).await?;
        let authority = Authority::from(&ap_client.instance);
        let group_data = get_actor_data(authority.root(), &group);
        if group_data.fep_1b12_administrators.as_ref()
            .is_some_and(|id| id.to_string() == add.target)
        {
            let member = ActorIdResolver::default().resolve(
                ap_client,
                db_pool,
                &add.object,
            ).await?;
            let db_client = &**get_database_client(db_pool).await?;
            if !can_add_remove_admins(db_client, actor_profile.id, group.id).await? {
                return Err(ValidationError("actor doesn't have a permission to add admins").into());
            };
            match add_group_admin(db_client, member.id, group.id).await {
                Ok(_) => (),
                Err(DatabaseError::AlreadyExists(_)) => return Ok(None),
                Err(other_error) => return Err(other_error.into()),
            };
            return Ok(Some(Descriptor::target("moderators")));
        };
    };
    log::warn!("unknown target: {}", add.target);
    Ok(None)
}
