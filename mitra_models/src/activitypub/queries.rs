use apx_core::url::canonical::CanonicalUri;
use chrono::{DateTime, Utc};
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_utils::files::FileInfo;

use crate::{
    database::{
        DatabaseClient,
        DatabaseError,
        DatabaseTypeError,
    },
    media::types::MediaInfo,
};
use super::types::ActivityPubObject;

pub async fn save_activity(
    db_client: &impl DatabaseClient,
    activity_id: &CanonicalUri,
    activity: &JsonValue,
) -> Result<bool, DatabaseError> {
    // Never overwrite existing object
    // (some servers produce activities and objects with same ID)
    let inserted_count = db_client.execute(
        "
        INSERT INTO activitypub_object (
            object_id,
            object_data
        )
        VALUES ($1, $2)
        ON CONFLICT (object_id)
        DO NOTHING
        ",
        &[&activity_id.to_string(), &activity],
    ).await?;
    let is_new = inserted_count > 0;
    Ok(is_new)
}

pub async fn save_actor(
    db_client: &impl DatabaseClient,
    actor_id: &CanonicalUri,
    actor_json: &JsonValue,
    profile_id: Uuid,
) -> Result<(), DatabaseError> {
    db_client.execute(
        "
        INSERT INTO activitypub_object (
            object_id,
            object_data,
            profile_id
        )
        VALUES ($1, $2, $3)
        ON CONFLICT (object_id)
        DO UPDATE SET
            object_data = $2,
            profile_id = $3
        ",
        &[
            &actor_id.to_string(),
            &actor_json,
            &profile_id,
        ],
    ).await?;
    Ok(())
}

pub async fn save_attributed_object(
    db_client: &impl DatabaseClient,
    object_id: &str,
    object_json: &JsonValue,
    post_id: Uuid,
) -> Result<(), DatabaseError> {
    db_client.execute(
        "
        INSERT INTO activitypub_object (
            object_id,
            object_data,
            post_id
        )
        VALUES ($1, $2, $3)
        ON CONFLICT (object_id)
        DO UPDATE SET
            object_data = $2,
            post_id = $3
        ",
        &[&object_id, &object_json, &post_id],
    ).await?;
    Ok(())
}

pub async fn get_object(
    db_client: &impl DatabaseClient,
    object_id: &CanonicalUri,
) -> Result<JsonValue, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT object_data
        FROM activitypub_object
        WHERE object_id = $1
        ",
        &[&object_id.to_string()],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("activitypub object"))?;
    let object_data = row.try_get("object_data")?;
    Ok(object_data)
}

pub async fn get_object_as_target(
    db_client: &impl DatabaseClient,
    object_id: &str,
    target: &str,
) -> Result<JsonValue, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT object_data
        FROM activitypub_object
        WHERE object_id = $1
        AND object_data -> 'to' @> to_jsonb($2::text)
        ",
        &[&object_id, &target],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("activitypub object"))?;
    let object_data = row.try_get("object_data")?;
    Ok(object_data)
}

pub async fn get_actor(
    db_client: &impl DatabaseClient,
    actor_id: &str,
) -> Result<JsonValue, DatabaseError> {
    // Actors can not be private
    let maybe_row = db_client.query_opt(
        "
        SELECT object_data
        FROM activitypub_object
        WHERE object_id = $1 AND profile_id IS NOT NULL
        ",
        &[&actor_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("activitypub object"))?;
    let object_data = row.try_get("object_data")?;
    Ok(object_data)
}

pub async fn delete_activitypub_objects(
    db_client: &impl DatabaseClient,
    created_before: DateTime<Utc>,
) -> Result<u64, DatabaseError> {
    // Don't delete actors, posts and activities in collections
    let deleted_count = db_client.execute(
        "
        DELETE FROM activitypub_object
        WHERE created_at < $1
            AND profile_id IS NULL
            AND post_id IS NULL
            AND NOT EXISTS (
                SELECT 1 FROM activitypub_collection_item
                WHERE object_id = activitypub_object.object_id
            )
        ",
        &[&created_before],
    ).await?;
    Ok(deleted_count)
}

pub async fn add_object_to_collection(
    db_client: &impl DatabaseClient,
    owner_id: Uuid,
    collection_id: &str,
    object_id: &str,
) -> Result<(), DatabaseError> {
    db_client.execute(
        "
        INSERT INTO activitypub_collection_item (
            owner_id,
            collection_id,
            object_id
        )
        VALUES ($1, $2, $3)
        ON CONFLICT (collection_id, object_id)
        DO NOTHING
        ",
        &[&owner_id, &collection_id, &object_id],
    ).await?;
    Ok(())
}

pub async fn add_relationship(
    db_client: &mut impl DatabaseClient,
    owner_id: Uuid,
    relationship_id: i32,
    collection_id: &CanonicalUri,
    object_id: &CanonicalUri,
) -> Result<(), DatabaseError> {
    let transaction = db_client.transaction().await?;
    let maybe_row = transaction.query_opt(
        "
        SELECT 1
        FROM activitypub_object
        WHERE object_id = $1
        FOR UPDATE
        ",
        &[&object_id.to_string()],
    ).await?;
    maybe_row.ok_or(DatabaseError::NotFound("activitypub object"))?;
    transaction.execute(
        "
        INSERT INTO activitypub_collection_item (
            owner_id,
            relationship_id,
            collection_id,
            object_id
        )
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (collection_id, object_id)
        DO NOTHING
        ",
        &[
            &owner_id,
            &relationship_id,
            &collection_id.to_string(),
            &object_id.to_string(),
        ],
    ).await?;
    transaction.commit().await?;
    Ok(())
}

pub async fn remove_object_from_collection(
    db_client: &impl DatabaseClient,
    collection_id: &str,
    object_id: &str,
) -> Result<(), DatabaseError> {
    db_client.execute(
        "
        DELETE FROM activitypub_collection_item
        WHERE collection_id = $1 AND object_id = $2
        ",
        &[&collection_id, &object_id],
    ).await?;
    Ok(())
}

pub async fn get_collection_items(
    db_client: &impl DatabaseClient,
    collection_id: &str,
    maybe_after_object_id: Option<&str>,
    limit: u16,
) -> Result<Vec<ActivityPubObject>, DatabaseError> {
    let maybe_after: Option<DateTime<Utc>> =
        if let Some(after_object_id) = maybe_after_object_id
    {
        let maybe_row = db_client.query_opt(
            "
            SELECT created_at
            FROM activitypub_object
            WHERE object_id = $1
            ",
            &[&after_object_id],
        ).await?;
        maybe_row
            .map(|row| row.try_get("created_at"))
            .transpose()?
    } else {
        None
    };
    // Reverse chronological order
    let rows = if let Some(after) = maybe_after {
        db_client.query(
            "
            SELECT activitypub_object
            FROM (
                SELECT activitypub_object
                FROM activitypub_object
                JOIN activitypub_collection_item USING (object_id)
                WHERE
                    collection_id = $1
                    AND activitypub_object.created_at > $2
                ORDER BY activitypub_object.created_at ASC
                LIMIT $3
            ) AS page_item
            ORDER BY (activitypub_object).created_at DESC
            ",
            &[
                &collection_id,
                &after,
                &i64::from(limit),
            ],
        ).await?
    } else {
        db_client.query(
            "
            SELECT activitypub_object
            FROM activitypub_object
            JOIN activitypub_collection_item USING (object_id)
            WHERE collection_id = $1
            ORDER BY activitypub_object.created_at DESC
            LIMIT $2
            ",
            &[&collection_id, &i64::from(limit)],
        ).await?
    };
    let items = rows.iter()
        .map(|row| row.try_get("activitypub_object"))
        .collect::<Result<_, _>>()?;
    Ok(items)
}

pub async fn delete_collection_items(
    db_client: &impl DatabaseClient,
    created_before: DateTime<Utc>,
) -> Result<u64, DatabaseError> {
    let deleted_count = db_client.execute(
        "
        DELETE FROM activitypub_object
        WHERE
            created_at < $1
            AND profile_id IS NULL
            AND post_id IS NULL
            AND EXISTS (
                SELECT 1 FROM activitypub_collection_item
                WHERE object_id = activitypub_object.object_id
            )
        ",
        &[&created_before],
    ).await?;
    Ok(deleted_count)
}

// Does not remove duplicates
pub async fn expand_collections(
    db_client: &impl DatabaseClient,
    audience: &[CanonicalUri],
) -> Result<Vec<String>, DatabaseError> {
    let audience: Vec<_> = audience.iter()
        .map(|target_id| target_id.to_string())
        .collect();
    let items_rows = db_client.query(
        "
        SELECT collection_id, object_id
        FROM activitypub_collection_item
        WHERE collection_id = ANY($1)
        ",
        &[&audience],
    ).await?;
    let items = items_rows.into_iter()
        .map(|row| {
            let collection_id: String = row.try_get("collection_id")?;
            let object_id: String = row.try_get("object_id")?;
            Ok((collection_id, object_id))
        })
        .collect::<Result<Vec<_>, DatabaseError>>()?;
    let mut expanded_audience = vec![];
    for target_id in audience {
        let collection_items: Vec<_> = items.iter()
            .filter(|(collection_id, _)| *collection_id == target_id)
            .map(|(_, object_id)| object_id.clone())
            .collect();
        if collection_items.len() > 0 {
            // Collection
            expanded_audience.extend(collection_items);
        } else {
            // Object or empty collection
            expanded_audience.push(target_id);
        };
    };
    Ok(expanded_audience)
}

pub async fn create_activitypub_media(
    db_client: &impl DatabaseClient,
    owner_id: Uuid,
    file_info: FileInfo,
) -> Result<(), DatabaseError> {
    let media_info = MediaInfo::local(file_info);
    db_client.execute(
        "
        INSERT INTO activitypub_media (
            owner_id,
            media
        )
        VALUES ($1, $2)
        ON CONFLICT (owner_id, digest) DO NOTHING
        ",
        &[&owner_id, &media_info],
    ).await?;
    Ok(())
}

pub async fn delete_activitypub_media(
    db_client: &impl DatabaseClient,
    owner_id: Uuid,
    digest: [u8; 32],
) -> Result<(), DatabaseError> {
    let digest_array_string = format!("{digest:?}");
    let deleted_count = db_client.execute(
        "
        DELETE FROM activitypub_media
        WHERE owner_id = $1 AND digest = $2
        ",
        &[&owner_id, &digest_array_string],
    ).await?;
    if deleted_count == 0 {
        return Err(DatabaseError::NotFound("media"));
    };
    Ok(())
}

pub async fn get_activitypub_media_by_digest(
    db_client: &impl DatabaseClient,
    digest: [u8; 32],
) -> Result<FileInfo, DatabaseError> {
    // Not checking owner
    let digest_array_string = format!("{digest:?}");
    let maybe_row = db_client.query_opt(
        "
        SELECT media
        FROM activitypub_media
        WHERE digest = $1
        LIMIT 1
        ",
        &[&digest_array_string],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("media"))?;
    let media_info = row.try_get("media")?;
    let file_info = match media_info {
        MediaInfo::File { file_info, .. } => file_info,
        _ => return Err(DatabaseTypeError.into()),
    };
    Ok(file_info)
}

pub async fn get_object_ids(
    db_client: &impl DatabaseClient,
) -> Result<Vec<String>, DatabaseError> {
    let rows = db_client.query(
        "
        SELECT unnest(array_remove(
            ARRAY[
                actor_json ->> 'id',
                actor_json ->> 'inbox',
                actor_json ->> 'outbox',
                actor_json ->> 'followers'
            ],
            NULL
        )) AS object_id
        FROM actor_profile
        WHERE actor_profile.actor_json IS NOT NULL
        UNION ALL
        SELECT public_key ->> 'id'
        FROM actor_profile
        CROSS JOIN jsonb_array_elements(actor_profile.public_keys) AS public_key
        UNION ALL
        SELECT payment_option ->> 'object_id'
        FROM actor_profile
        CROSS JOIN jsonb_array_elements(actor_profile.payment_options) AS payment_option
        WHERE payment_option ->> 'object_id' IS NOT NULL
        UNION ALL
        SELECT post.object_id
        FROM post
        WHERE post.object_id IS NOT NULL
        UNION ALL
        SELECT unnest(array_remove(
            ARRAY[
                conversation.object_id,
                conversation.audience
            ],
            NULL
        ))
        FROM conversation
        WHERE conversation.audience IS NOT NULL
        UNION ALL
        SELECT follow_request.activity_id
        FROM follow_request
        WHERE follow_request.activity_id IS NOT NULL
        UNION ALL
        SELECT post_reaction.activity_id
        FROM post_reaction
        WHERE post_reaction.activity_id IS NOT NULL
        UNION ALL
        SELECT emoji.object_id
        FROM emoji
        WHERE emoji.object_id IS NOT NULL
        UNION ALL
        SELECT invoice.object_id
        FROM invoice
        WHERE invoice.object_id IS NOT NULL
        ",
        &[],
    ).await?;
    let object_ids = rows.iter()
        .map(|row| row.try_get("object_id"))
        .collect::<Result<_, _>>()?;
    Ok(object_ids)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use serial_test::serial;
    use crate::{
        accounts::test_utils::create_test_nomadic_account,
        database::test_utils::create_test_database,
        posts::test_utils::create_test_remote_post,
        profiles::test_utils::create_test_remote_profile,
    };
    use super::*;

    #[tokio::test]
    #[serial]
    async fn test_save_activity() {
        let db_client = &create_test_database().await;
        let activity_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/1";
        let canonical_activity_id = CanonicalUri::parse_canonical(activity_id).unwrap();
        let activity = json!({
            "id": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/1",
            "actor": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
            "type": "Create",
            "object": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1",
        });
        // Create
        let is_new = save_activity(
            db_client,
            &canonical_activity_id,
            &activity,
        ).await.unwrap();
        assert!(is_new);
        // Update
        let is_new = save_activity(
            db_client,
            &canonical_activity_id,
            &activity,
        ).await.unwrap();
        assert!(!is_new);
    }

    #[tokio::test]
    #[serial]
    async fn test_save_actor() {
        let db_client = &mut create_test_database().await;
        let actor_id_str = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let actor_id = CanonicalUri::parse_canonical(actor_id_str).unwrap();
        let profile = create_test_remote_profile(
            db_client,
            "test",
            "social.example",
            actor_id_str,
        ).await;

        // Create
        let actor_json = json!({
            "type": "Person",
            "id": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
            "inbox": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/inbox",
            "outbox": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/outbox",
            "name": "test-1",
        });
        save_actor(db_client, &actor_id, &actor_json, profile.id).await.unwrap();

        // Update
        let actor_json = json!({
            "type": "Person",
            "id": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
            "inbox": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/inbox",
            "outbox": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/outbox",
            "name": "test-2",
        });
        save_actor(db_client, &actor_id, &actor_json, profile.id).await.unwrap();

        // Get
        let actor_json_stored = get_actor(db_client, actor_id_str).await.unwrap();
        assert_eq!(actor_json_stored, actor_json);
    }

    #[tokio::test]
    #[serial]
    async fn test_save_attributed_object() {
        let db_client = &mut create_test_database().await;
        let canonical_actor_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let profile = create_test_remote_profile(
            db_client,
            "test",
            "social.example",
            canonical_actor_id,
        ).await;
        let canonical_object_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1";
        let post = create_test_remote_post(
            db_client,
            profile.id,
            "test",
            canonical_object_id,
        ).await;

        // Create
        let object_json = json!({
            "type": "Note",
            "id": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1",
            "attributedTo": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
            "content": "test",
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
        });
        save_attributed_object(
            db_client,
            canonical_object_id,
            &object_json,
            post.id,
        ).await.unwrap();

        // Get
        let object_json_stored = get_object_as_target(
            db_client,
            canonical_object_id,
            "https://www.w3.org/ns/activitystreams#Public",
        ).await.unwrap();
        assert_eq!(object_json_stored, object_json);
    }

    #[tokio::test]
    #[serial]
    async fn test_get_object_as_target() {
        let db_client = &create_test_database().await;
        let activity_id = "https://social.example/activities/123";
        let canonical_activity_id = CanonicalUri::parse_canonical(activity_id).unwrap();
        let target_id = "https://social.example/users/2";
        let activity = json!({
            "id": activity_id,
            "type": "Like",
            "actor": "https://social.example/users/1",
            "object": "https://social.example/objects/321",
            "to": [target_id],
        });
        save_activity(
            db_client,
            &canonical_activity_id,
            &activity,
        ).await.unwrap();
        let activity_found = get_object_as_target(
            db_client,
            activity_id,
            target_id,
        ).await.unwrap();
        assert_eq!(activity_found, activity);
        let error = get_object_as_target(
            db_client,
            activity_id,
            "https://www.w3.org/ns/activitystreams#Public",
        ).await.err().unwrap();
        assert_eq!(error.to_string(), "activitypub object not found");
    }

    #[tokio::test]
    #[serial]
    async fn test_add_object_to_collection() {
        let db_client = &mut create_test_database().await;
        let canonical_actor_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let account = create_test_nomadic_account(
            db_client,
            "test",
            canonical_actor_id,
        ).await;
        // Create activity
        let activity_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/321";
        let canonical_activity_id = CanonicalUri::parse_canonical(activity_id).unwrap();
        let activity = json!({
            "id": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/321",
            "type": "Create",
            "actor": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
            "object": "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/321",
        });
        save_activity(db_client, &canonical_activity_id, &activity).await.unwrap();

        // Add to collection
        let canonical_collection_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/outbox";
        add_object_to_collection(
            db_client,
            account.id,
            canonical_collection_id,
            &canonical_activity_id.to_string(),
        ).await.unwrap();
        // Re-add
        add_object_to_collection(
            db_client,
            account.id,
            canonical_collection_id,
            &canonical_activity_id.to_string(),
        ).await.unwrap();
        // Read collection
        let items = get_collection_items(
            db_client,
            canonical_collection_id,
            None,
            10,
        ).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].object_data, activity);

        // Remove from collection
        remove_object_from_collection(
            db_client,
            canonical_collection_id,
            &canonical_activity_id.to_string(),
        ).await.unwrap();
        let items = get_collection_items(
            db_client,
            canonical_collection_id,
            None,
            10,
        ).await.unwrap();
        assert_eq!(items.len(), 0);
    }

    #[tokio::test]
    #[serial]
    async fn test_get_collection_items_with_cursor() {
        let db_client = &mut create_test_database().await;
        let actor_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let account = create_test_nomadic_account(
            db_client,
            "test",
            actor_id,
        ).await;
        let activity_1_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/1";
        let activity_2_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/2";
        let activity_3_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/activities/3";
        let activity = json!({});
        let collection_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor/outbox";
        save_activity(
            db_client,
            &CanonicalUri::parse(activity_1_id).unwrap(),
            &activity,
        ).await.unwrap();
        save_activity(
            db_client,
            &CanonicalUri::parse(activity_2_id).unwrap(),
            &activity,
        ).await.unwrap();
        save_activity(
            db_client,
            &CanonicalUri::parse(activity_3_id).unwrap(),
            &activity,
        ).await.unwrap();
        add_object_to_collection(
            db_client,
            account.id,
            collection_id,
            activity_1_id,
        ).await.unwrap();
        add_object_to_collection(
            db_client,
            account.id,
            collection_id,
            activity_2_id,
        ).await.unwrap();
        add_object_to_collection(
            db_client,
            account.id,
            collection_id,
            activity_3_id,
        ).await.unwrap();

        let items = get_collection_items(
            db_client,
            collection_id,
            None,
            10,
        ).await.unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].object_id, activity_3_id);
        assert_eq!(items[1].object_id, activity_2_id);
        assert_eq!(items[2].object_id, activity_1_id);

        let items = get_collection_items(
            db_client,
            collection_id,
            Some(activity_1_id),
            10,
        ).await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].object_id, activity_3_id);
        assert_eq!(items[1].object_id, activity_2_id);

        let items = get_collection_items(
            db_client,
            collection_id,
            Some("https://social.example/test"), // unknown ID
            10,
        ).await.unwrap();
        assert_eq!(items.len(), 3);
    }

    #[tokio::test]
    #[serial]
    async fn test_expand_collections() {
        let db_client = &create_test_database().await;
        let actor_id = "https://social.example/actor";
        let audience = vec![
            CanonicalUri::parse_canonical(actor_id).unwrap(),
        ];
        let expanded_audience = expand_collections(
            db_client,
            &audience,
        ).await.unwrap();
        assert_eq!(expanded_audience.len(), 1);
        assert_eq!(expanded_audience[0], actor_id);
    }

    #[tokio::test]
    #[serial]
    async fn test_create_activitypub_media() {
        let db_client = &mut create_test_database().await;
        let canonical_actor_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let account = create_test_nomadic_account(
            db_client,
            "test",
            canonical_actor_id,
        ).await;
        let media_info = MediaInfo::png_for_test();
        let MediaInfo::File { file_info, .. } = &media_info else {
            unreachable!();
        };
        create_activitypub_media(
            db_client,
            account.id,
            file_info.clone(),
        ).await.unwrap();

        let db_file_info = get_activitypub_media_by_digest(
            db_client,
            file_info.digest,
        ).await.unwrap();
        assert_eq!(db_file_info.file_name, file_info.file_name);
    }

    #[tokio::test]
    #[serial]
    async fn test_delete_activitypub_media() {
        let db_client = &mut create_test_database().await;
        let account = create_test_nomadic_account(
            db_client,
            "test",
            "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
        ).await;
        let MediaInfo::File { file_info, .. } = MediaInfo::png_for_test() else {
            unreachable!();
        };
        create_activitypub_media(
            db_client,
            account.id,
            file_info.clone(),
        ).await.unwrap();

        delete_activitypub_media(
            db_client,
            account.id,
            file_info.digest,
        ).await.unwrap();
    }

    #[tokio::test]
    #[serial]
    async fn test_get_object_ids() {
        let db_client = &mut create_test_database().await;
        let ids = get_object_ids(db_client).await.unwrap();
        assert_eq!(ids.len(), 0);
    }
}
