use uuid::Uuid;

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    activitypub::queries::add_relationship,
    database::{DatabaseClient, DatabaseError},
    groups::helpers::{join_private_group, leave_private_group},
    notifications::helpers::{
        create_follow_request_notification,
        create_group_membership_request_notifications,
    },
    profiles::types::DbActorProfile,
    relationships::{
        helpers::create_follow_request,
        queries::{
            follow_request_accepted,
            get_relationship_by_id,
            unfollow,
        },
        types::RelationshipDetailed,
    },
};

use crate::{
    adapters::users::get_actor_data,
    authority::{Authority, AuthorityRoot},
    builders::{
        follow::prepare_follow,
        undo_follow::prepare_undo_follow,
    },
    utils::parse_id_from_db_lenient,
};

// Returns the follower profile
pub async fn accept_and_add_follower(
    authority_root: &AuthorityRoot,
    db_client: &mut impl DatabaseClient,
    follow_request_id: Uuid,
) -> Result<DbActorProfile, DatabaseError> {
    let mut transaction = db_client.transaction().await?;
    let relationship_id =
        follow_request_accepted(&mut transaction, follow_request_id).await?;
    let RelationshipDetailed { source, target, .. } =
        get_relationship_by_id(&transaction, relationship_id).await?;
    if target.is_private_group() {
        join_private_group(
            &transaction,
            source.id,
            target.id,
        ).await?;
    };
    let source_actor_data = get_actor_data(authority_root, &source);
    let target_actor_data = get_actor_data(authority_root, &target);
    if let Some(followers_id) = target_actor_data.followers {
        let canonical_followers_id =
            parse_id_from_db_lenient(&followers_id)?;
        let canonical_follower_id =
            parse_id_from_db_lenient(&source_actor_data.id)?;
        match add_relationship(
            &mut transaction,
            target.id, // collection owner
            relationship_id,
            &canonical_followers_id,
            &canonical_follower_id,
        ).await {
            Ok(_) => {
                if target.has_portable_account() {
                    log::info!("added actor to followers collection");
                };
            },
            Err(DatabaseError::NotFound(_)) =>
                log::warn!(
                    "can't update followers collection: actor not found ({})",
                    canonical_follower_id,
                ),
            Err(other_error) => return Err(other_error),
        };
    } else {
        // No `followers` collection, no delivery.
        // Local actors always have a `followers` collection.
        log::warn!("actor doesn't have followers collection");
    };
    transaction.commit().await?;
    Ok(source)
}

pub async fn follow_or_create_request(
    db_client: &mut impl DatabaseClient,
    instance: &Instance,
    current_user: &UserAccountDetailed,
    target_profile: &DbActorProfile,
) -> Result<(), DatabaseError> {
    match create_follow_request(
        db_client,
        current_user.id,
        target_profile.id,
    ).await {
        Ok(follow_request) => {
            if let Some(ref remote_actor) = target_profile.actor_json {
                // Remote target
                prepare_follow(
                    db_client,
                    instance,
                    current_user,
                    remote_actor,
                    follow_request.id,
                ).await?.enqueue(db_client).await?;
            } else if target_profile.manually_approves_followers {
                if target_profile.is_group() {
                    create_group_membership_request_notifications(
                        db_client,
                        target_profile.id,
                    ).await?;
                } else {
                    create_follow_request_notification(
                        db_client,
                        current_user.id,
                        target_profile.id,
                    ).await?;
                };
            } else {
                // Auto-accept if local profile is not locked
                let authority = Authority::from(instance);
                accept_and_add_follower(
                    authority.root(),
                    db_client,
                    follow_request.id,
                ).await?;
            };
        },
        // Do nothing if request has already been sent,
        // or if already following
        Err(DatabaseError::AlreadyExists(_)) => (),
        Err(other_error) => return Err(other_error),
    };
    Ok(())
}

pub async fn unfollow_and_leave(
    db_client: &mut impl DatabaseClient,
    source: &DbActorProfile,
    target: &DbActorProfile,
) -> Result<Option<(Uuid, bool)>, DatabaseError> {
    let mut transaction = db_client.transaction().await?;
    let maybe_follow_request_deleted = unfollow(
        &mut transaction,
        source.id,
        target.id,
    ).await?;
    if target.is_private_group() {
        leave_private_group(
            &transaction,
            source.id,
            target.id,
        ).await?;
    };
    transaction.commit().await?;
    Ok(maybe_follow_request_deleted)
}

pub async fn unfollow_and_undo(
    db_client: &mut impl DatabaseClient,
    instance: &Instance,
    source: &UserAccountDetailed,
    target: &DbActorProfile,
) -> Result<(), DatabaseError> {
    let maybe_follow_request_deleted = unfollow_and_leave(
        db_client,
        &source.profile,
        target,
    ).await?;
    if let Some(ref remote_actor) = target.actor_json {
        // Remote follow
        let (
            follow_request_id,
            follow_request_has_deprecated_ap_id,
        ) = maybe_follow_request_deleted
            .ok_or(DatabaseError::type_error())?;
        prepare_undo_follow(
            db_client,
            instance,
            source,
            remote_actor,
            follow_request_id,
            follow_request_has_deprecated_ap_id,
        ).await?.enqueue(db_client).await?;
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use serial_test::serial;
    use mitra_models::{
        accounts::test_utils::create_test_user,
        database::test_utils::create_test_database,
        relationships::{
            helpers::create_follow_request,
            queries::has_relationship,
            types::RelationshipType,
        },
    };
    use super::*;

    #[tokio::test]
    #[serial]
    async fn test_accept_and_add_follower() {
        let db_client = &mut create_test_database().await;
        let source = create_test_user(db_client, "source").await;
        let target = create_test_user(db_client, "target").await;
        let authority = Authority::server_unchecked("https://social.example");
        let follow_request = create_follow_request(
            db_client,
            source.id,
            target.id,
        ).await.unwrap();
        // Should succeed even if actor JSON is not stored
        let returned_source = accept_and_add_follower(
            authority.root(),
            db_client,
            follow_request.id,
        ).await.unwrap();
        assert_eq!(returned_source.id, source.id);
        let is_follower = has_relationship(
            db_client,
            source.id,
            target.id,
            RelationshipType::Follow,
        ).await.unwrap();
        assert!(is_follower);
    }
}
