use uuid::Uuid;

use crate::{
    accounts::{
        queries::get_users_by_role,
        types::Role,
    },
    database::{DatabaseClient, DatabaseError},
    conversations::helpers::is_conversation_muted,
    groups::helpers::get_affiliated_profiles,
    relationships::{
        queries::has_relationship,
        types::RelationshipType,
    },
};

use super::queries::create_notification;
use super::types::EventType;

pub async fn create_follow_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        None,
        EventType::Follow,
    ).await
}

pub async fn create_follow_request_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        None,
        EventType::FollowRequest,
    ).await
}

pub async fn create_reply_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    post_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        Some(post_id),
        None,
        None,
        None,
        EventType::Reply,
    ).await
}

pub async fn create_reaction_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    post_id: Uuid,
    reaction_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        Some(post_id),
        Some(reaction_id),
        None,
        None,
        EventType::Reaction,
    ).await
}

pub async fn create_mention_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    post_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    if is_conversation_muted(
        db_client,
        recipient_id,
        post_id,
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        Some(post_id),
        None,
        None,
        None,
        EventType::Mention,
    ).await
}

pub async fn create_repost_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    post_id: Uuid,
) -> Result<(), DatabaseError> {
    if has_relationship(
        db_client,
        recipient_id,
        sender_id,
        RelationshipType::Mute
    ).await? {
        return Ok(());
    };
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        Some(post_id),
        None,
        None,
        None,
        EventType::Repost,
    ).await
}

pub async fn create_subscriber_payment_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    invoice_id: Uuid,
) -> Result<(), DatabaseError> {
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        Some(invoice_id),
        None,
        EventType::SubscriberPayment,
    ).await
}

pub async fn create_subscriber_leaving_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
) -> Result<(), DatabaseError> {
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        None,
        EventType::SubscriberLeaving,
    ).await
}

pub async fn create_subscription_expiration_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
) -> Result<(), DatabaseError> {
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        None,
        EventType::SubscriptionExpiration,
    ).await
}

pub async fn create_move_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
) -> Result<(), DatabaseError> {
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        None,
        EventType::Move,
    ).await
}

pub async fn create_signup_notifications(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
) -> Result<(), DatabaseError> {
    let admins = get_users_by_role(db_client, Role::Admin).await?;
    for recipient_id in admins {
        create_notification(
            db_client,
            sender_id,
            recipient_id,
            None,
            None,
            None,
            None,
            EventType::SignUp,
        ).await?;
    };
    Ok(())
}

pub async fn create_moderation_warning_notification(
    db_client: &impl DatabaseClient,
    sender_id: Uuid,
    recipient_id: Uuid,
    moderation_action_id: Uuid,
) -> Result<(), DatabaseError> {
    create_notification(
        db_client,
        sender_id,
        recipient_id,
        None,
        None,
        None,
        Some(moderation_action_id),
        EventType::ModerationWarning,
    ).await
}

pub async fn create_group_membership_request_notifications(
    db_client: &impl DatabaseClient,
    group_id: Uuid,
) -> Result<(), DatabaseError> {
    let affiliated = get_affiliated_profiles(db_client, group_id).await?;
    let admins = affiliated.into_iter()
        .filter(|related| related.relationship_type == RelationshipType::GroupAdmin)
        .filter(|related| related.profile.has_user_account())
        .map(|related| related.profile.id);
    for recipient_id in admins {
        create_notification(
            db_client,
            group_id,
            recipient_id,
            None,
            None,
            None,
            None,
            EventType::GroupMembershipRequest,
        ).await?;
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use serial_test::serial;
    use crate::{
        accounts::test_utils::create_test_user,
        database::test_utils::create_test_database,
        notifications::queries::get_notifications,
    };
    use super::*;

    #[tokio::test]
    #[serial]
    async fn test_create_follow_notification() {
        let db_client = &mut create_test_database().await;
        let user_1 = create_test_user(db_client, "test1").await;
        let user_2 = create_test_user(db_client, "test2").await;
        create_follow_notification(
            db_client,
            user_2.id,
            user_1.id,
        ).await.unwrap();
        let notifications = get_notifications(
            db_client,
            user_1.id,
            None,
            None,
            5,
        ).await.unwrap();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].sender.id, user_2.id);
        assert_eq!(notifications[0].post.is_none(), true);
        assert!(notifications[0].reaction_content.is_none());
        assert!(notifications[0].payment_amount.is_none());
        assert_eq!(notifications[0].event_type, EventType::Follow);
    }
}
