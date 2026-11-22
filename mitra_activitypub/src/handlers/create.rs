use apx_core::url::http_uri::HttpUri;
use apx_sdk::{
    authentication::{verify_portable_object, AuthenticationError},
    deserialization::{deserialize_into_object_id, object_to_id},
    utils::is_public,
};
use serde::Deserialize;
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_adapters::dynamic_config::get_dynamic_config;
use mitra_config::Config;
use mitra_models::{
    database::{
        get_database_client,
        DatabaseClient,
        DatabaseConnectionPool,
        DatabaseError,
    },
    filter_rules::types::FilterAction,
    profiles::queries::get_remote_profiles_by_actor_ids,
    relationships::queries::is_local_or_followed,
};
use mitra_validators::errors::ValidationError;

use crate::{
    authority::Authority,
    builders::add_context_activity::sync_conversation,
    identifiers::{
        canonicalize_id,
        parse_local_actor_id,
    },
    importers::{
        get_post_by_object_id,
        import_post,
        ApClient,
    },
    ownership::{parse_attributed_to, verify_object_owner},
};

use super::{
    note::{
        get_audience,
        get_object_content,
        AttributedObject,
        AttributedObjectJson,
    },
    question_vote::{handle_question_vote, is_question_vote},
    Descriptor,
    HandlerError,
    HandlerResult,
};

async fn check_unsolicited_message(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    object: &AttributedObject,
    sender_id: &str,
) -> Result<(), HandlerError> {
    let canonical_sender_id = canonicalize_id(sender_id)?.to_string();
    let audience = get_audience(object)?;
    if !audience.iter().any(is_public) {
        return Ok(());
    };
    let has_local_recipients = audience.iter().any(|actor_id| {
        parse_local_actor_id(authority, actor_id).is_ok()
    });
    if has_local_recipients {
        return Ok(());
    };
    let has_portable_local_recipients =
        get_remote_profiles_by_actor_ids(db_client, &audience)
            .await?
            .into_iter()
            .any(|profile| profile.has_portable_account());
    if has_portable_local_recipients {
        return Ok(());
    };
    // is_local_or_followed returns true if actor has local account
    // Possible cause: a failure to process Undo(Follow)
    let sender_has_followers =
        is_local_or_followed(db_client, &canonical_sender_id).await?;
    if sender_has_followers {
        return Ok(());
    };
    // Is it a reply to a known post?
    let is_disconnected = if let Some(ref in_reply_to_id) = object.in_reply_to {
        let canonical_in_reply_to_id = canonicalize_id(in_reply_to_id)?;
        match get_post_by_object_id(
            db_client,
            authority,
            &canonical_in_reply_to_id,
        ).await {
            Ok(_) => false,
            Err(DatabaseError::NotFound(_)) => true,
            Err(other_error) => return Err(other_error.into()),
        }
    } else {
        true
    };
    if !is_disconnected {
        return Ok(());
    };
    let error_message =
        format!("unsolicited message from {canonical_sender_id}");
    Err(HandlerError::Filtered(error_message))
}

#[derive(Deserialize)]
struct CreateNote {
    #[serde(deserialize_with = "deserialize_into_object_id")]
    actor: String,
    object: JsonValue,
}

pub async fn handle_create(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
    maybe_announced_by_group_id: Option<Uuid>,
    maybe_sender_id: Option<&str>,
    is_authenticated: bool,
) -> HandlerResult {
    let CreateNote {
        actor: activity_actor,
        mut object,
    } = serde_json::from_value(activity.clone())?;

    // Authentication
    let is_not_embedded = object.as_str().is_some();
    if is_not_embedded || !is_authenticated {
        // Fetch object if it is not embedded or if activity is forwarded
        let object_id = object_to_id(&activity["object"])
            .map_err(|_| ValidationError("invalid activity object"))?;
        object = ap_client.fetch_object(&object_id).await?;
        log::info!("fetched object {}", object_id);
    };
    match verify_portable_object(&object) {
        Ok(_) => (),
        Err(AuthenticationError::InvalidObjectID(message)) => {
            return Err(ValidationError(message).into());
        },
        Err(AuthenticationError::NotPortable) => (),
        Err(other_error) => {
            log::warn!("{other_error}");
            return Err(ValidationError("invalid portable object").into());
        },
    };
    // Authorization
    let author_id = parse_attributed_to(&object["attributedTo"])?;
    if author_id != activity_actor {
        return Err(ValidationError("actor is not authorized to create object").into());
    };
    verify_object_owner(&object)?;

    if is_question_vote(&object) {
        return handle_question_vote(config, ap_client, db_pool, object).await;
    };
    let object: AttributedObjectJson = serde_json::from_value(object)?;
    if let Some(sender_id) = maybe_sender_id {
        let db_client = &**get_database_client(db_pool).await?;
        let authority = Authority::from(&ap_client.instance);
        check_unsolicited_message(
            db_client,
            &authority,
            &object.inner,
            sender_id,
        ).await?;
        // TODO: FEP-EF61: keyword filtering for portable messages
        if let Ok(http_uri) = HttpUri::parse(&author_id) {
            let author_hostname = http_uri.hostname();
            let (maybe_title, content) = get_object_content(&object.inner)?;
            let full_text = format!(
                "{} {}",
                maybe_title.unwrap_or_default(),
                content,
            );
            if ap_client.filter.is_action_required(
                author_hostname.as_str(),
                FilterAction::RejectKeywords,
            ) {
                let dynamic_config = get_dynamic_config(db_client).await?;
                for keyword in dynamic_config.filter_keywords {
                    if !full_text.contains(&keyword) {
                        continue;
                    };
                    let error_message = format!(r#"rejected keyword "{keyword}""#);
                    return Err(HandlerError::Filtered(error_message));
                };
            };
        };
    };

    let object_id = object.id().to_owned();
    let object_type = object.inner.object_type.clone();
    let post = import_post(
        ap_client,
        db_pool,
        object_id,
        Some(object),
        maybe_announced_by_group_id,
    ).await?;
    // NOTE: import_post always returns a post; activity will be re-distributed
    let db_client = &**get_database_client(db_pool).await?;
    sync_conversation(
        db_client,
        &ap_client.instance,
        post.expect_conversation(),
        activity,
        post.visibility,
    ).await?;
    Ok(Some(Descriptor::object(object_type)))
}
