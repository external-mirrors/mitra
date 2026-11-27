use actix_web::{
    delete,
    dev::ConnectionInfo,
    get,
    http::Uri,
    post,
    patch,
    web,
    HttpResponse,
    Scope,
};
use actix_web_httpauth::extractors::bearer::BearerAuth;
use apx_sdk::core::crypto::{
    eddsa::generate_ed25519_key,
    rsa::generate_rsa_key,
};
use uuid::Uuid;

use mitra_activitypub::{
    adapters::{
        follow_requests::accept_and_add_follower,
        users::{
            create_or_update_local_actor,
            delete_account,
            get_actor_data,
        },
    },
    authority::Authority,
    builders::{
        accept_follow::prepare_accept_follow,
        reject_follow::prepare_reject_follow,
        update_person::prepare_update_person,
    },
    identifiers::group_membership_request_activity_id,
};
use mitra_config::Config;
use mitra_models::{
    accounts::queries::get_group_account_by_id,
    database::{
        get_database_client,
        DatabaseConnectionPool,
    },
    groups::{
        helpers::{
            can_manage_group,
            create_group,
            get_affiliated_profiles,
            get_group_by_id,
            leave_private_group,
        },
        queries::get_related_groups,
        types::GroupCreateData,
    },
    posts::helpers::can_create_post,
    profiles::{
        queries::{
            get_profile_by_id,
            update_profile,
        },
        types::ProfileUpdateData,
    },
    relationships::{
        helpers::{create_follow_request, remove_follower},
        queries::{
            follow_request_rejected,
            get_follow_request_by_participants,
            get_follow_requests_paginated,
            get_followers_paginated,
        },
        types::{FollowRequestDirection, RelationshipType},
    },
};
use mitra_services::media::MediaServer;
use mitra_validators::{
    groups::{
        clean_group_create_data,
        validate_group_create_data,
    },
    profiles::clean_profile_update_data,
};

use crate::{
    http::{
        get_request_base_url,
    },
    mastodon_api::{
        accounts::{
            helpers::{
                parse_microsyntaxes,
                parse_profile_bio,
            },
            types::{Account, FollowListQueryParams},
        },
        auth::get_current_user,
        errors::MastodonError,
        follow_requests::types::RequestListQueryParams,
        media_server::ClientMediaServer,
        pagination::{get_last_item, get_paginated_response},
    },
};

use super::types::{
    Affiliation,
    GroupCreateForm,
    GroupListQueryParams,
    GroupSource,
    GroupUpdateForm,
    MembershipRequestForm,
};

#[post("")]
async fn create_group_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_form: web::Json<GroupCreateForm>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    if !can_create_post(&current_user) {
        return Err(MastodonError::PermissionError);
    };
    let maybe_bio_source = group_form.description.clone();
    let maybe_bio_html = parse_profile_bio(maybe_bio_source.as_ref())?;
    let profile_text = parse_microsyntaxes(
        db_client,
        None,
        maybe_bio_html.as_ref(),
    ).await?;
    let rsa_secret_key = match web::block(generate_rsa_key).await {
        Ok(Ok(secret_key)) => secret_key,
        Ok(Err(error)) => return Err(MastodonError::from_internal(error)),
        Err(error) => return Err(MastodonError::from_internal(error)),
    };
    let ed25519_secret_key = generate_ed25519_key();
    let mut group_data = GroupCreateData {
        group_type: group_form.group_type()?,
        username: group_form.name.clone(),
        bio: profile_text.bio,
        bio_source: maybe_bio_source,
        emojis: profile_text.emojis,
        rsa_secret_key,
        ed25519_secret_key,
    };
    clean_group_create_data(&mut group_data);
    validate_group_create_data(&group_data)?;
    let group = create_group(
        db_client,
        current_user.id,
        group_data,
    ).await?;
    create_or_update_local_actor(&config, db_client, &group).await?;
    let follow_request = create_follow_request(
        db_client,
        current_user.id,
        group.id,
    ).await?;
    let authority = Authority::from(&config.instance());
    accept_and_add_follower(
        authority.root(),
        db_client,
        follow_request.id,
    ).await?;
    let base_url = get_request_base_url(connection_info);
    let media_server = ClientMediaServer::new(&config, &base_url);
    let account = Account::from_profile(
        &authority,
        &media_server,
        group.profile,
    );
    Ok(HttpResponse::Ok().json(account))
}

// TODO: use /api/v1/groups
#[get("/followed")]
async fn get_followed_groups_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    query_params: web::Query<GroupListQueryParams>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &**get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let groups = get_related_groups(
        db_client,
        current_user.id,
        query_params.filter()?,
        query_params.offset,
        query_params.limit.inner(),
    ).await?;
    let base_url = get_request_base_url(connection_info);
    let authority = Authority::from(&config.instance());
    let media_server = ClientMediaServer::new(&config, &base_url);
    let accounts: Vec<Account> = groups.into_iter()
        .map(|profile| Account::from_profile(
            &authority,
            &media_server,
            profile,
        ))
        .collect();
    Ok(HttpResponse::Ok().json(accounts))
}

#[get("/{group_id}/source")]
async fn get_group_source(
    auth: BearerAuth,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_account_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let source = GroupSource {
        description: group.profile.bio_source,
    };
    Ok(HttpResponse::Ok().json(source))
}

#[patch("/{group_id}")]
async fn update_group_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
    group_form: web::Json<GroupUpdateForm>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let mut group = get_group_account_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let mut group_data = ProfileUpdateData::from(&group.profile);
    // Partial update
    if let Some(ref bio_source) = group_form.description {
        let maybe_bio_html = parse_profile_bio(Some(bio_source))?;
        let profile_text = parse_microsyntaxes(
            db_client,
            None,
            maybe_bio_html.as_ref(),
        ).await?;
        group_data.bio = profile_text.bio;
        group_data.bio_source = Some(bio_source.clone());
        group_data.emojis = profile_text.emojis;
    };
    clean_profile_update_data(&mut group_data)?;
    let (updated_profile, _) = update_profile(
        db_client,
        group.id,
        group_data,
    ).await?;
    group.profile = updated_profile;
    create_or_update_local_actor(&config, db_client, &group).await?;

    let media_server = MediaServer::new(&config);
    let instance = config.instance();
    prepare_update_person(
        db_client,
        &instance,
        &media_server,
        &group,
    ).await?.enqueue(db_client).await?;

    let base_url = get_request_base_url(connection_info);
    let authority = Authority::from(&instance);
    let media_server = ClientMediaServer::new(&config, &base_url);
    let account = Account::from_profile(
        &authority,
        &media_server,
        group.profile,
    );
    Ok(HttpResponse::Ok().json(account))
}

#[delete("/{group_id}")]
async fn delete_group_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_account_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    delete_account(&config, db_client, &group).await?;
    let empty = serde_json::json!({});
    Ok(HttpResponse::NoContent().json(empty))
}

#[get("/{group_id}/members")]
async fn group_members_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let _current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_by_id(db_client, *group_id).await?;
    let base_url = get_request_base_url(connection_info);
    let authority = Authority::from(&config.instance());
    let media_server = ClientMediaServer::new(&config, &base_url);
    // Member list is always public
    let mut affiliated = get_affiliated_profiles(db_client, group.id).await?;
    affiliated.sort_by_key(|related_profile| {
        let weight = match related_profile.relationship_type {
            RelationshipType::GroupAdmin => 0,
            RelationshipType::GroupMember => 1,
            _ => 2,
        };
        (related_profile.profile.id, weight)
    });
    affiliated.dedup_by_key(|related_profile| related_profile.profile.id);
    let affiliations: Vec<_> = affiliated
        .into_iter()
        .map(|related_profile| Affiliation::from_related_profile(
            &authority,
            &media_server,
            related_profile,
        ))
        .collect();
    Ok(HttpResponse::Ok().json(affiliations))
}

#[delete("/{group_id}/members/{member_id}")]
async fn remove_group_member_view(
    auth: BearerAuth,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id_and_member_id: web::Path<(Uuid, Uuid)>,
) -> Result<HttpResponse, MastodonError> {
    let (group_id, member_id) = group_id_and_member_id.into_inner();
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_account_by_id(db_client, group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    // TODO: send activity to all members
    remove_follower(db_client, member_id, group.id).await?;
    leave_private_group(db_client, member_id, group.id).await?;
    let empty = serde_json::json!({});
    Ok(HttpResponse::NoContent().json(empty))
}

#[get("/{group_id}/followers")]
async fn group_followers_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
    request_uri: Uri,
    query_params: web::Query<FollowListQueryParams>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &**get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let followers = get_followers_paginated(
        db_client,
        group.id,
        query_params.max_id,
        query_params.limit.inner(),
    ).await?;
    let maybe_last_id = get_last_item(&followers, &query_params.limit)
        .map(|item| item.related_id);
    let base_url = get_request_base_url(connection_info);
    let authority = Authority::from(&config.instance());
    let media_server = ClientMediaServer::new(&config, &base_url);
    let accounts: Vec<Account> = followers.into_iter()
        .map(|item| Account::from_profile(
            &authority,
            &media_server,
            item.profile,
        ))
        .collect();
    let response = get_paginated_response(
        &base_url,
        &request_uri,
        accounts,
        maybe_last_id,
    );
    Ok(response)
}

#[get("/{group_id}/membership_requests")]
async fn group_membership_requests_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    connection_info: ConnectionInfo,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
    request_uri: Uri,
    query_params: web::Query<RequestListQueryParams>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    let group = get_group_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let profiles = get_follow_requests_paginated(
        db_client,
        group.id,
        FollowRequestDirection::Incoming,
        query_params.max_id,
        query_params.limit.inner(),
    ).await?;
    let maybe_last_id = get_last_item(&profiles, &query_params.limit)
        .map(|item| item.related_id);
    let base_url = get_request_base_url(connection_info);
    let authority = Authority::from(&config.instance());
    let media_server = ClientMediaServer::new(&config, &base_url);
    let accounts: Vec<Account> = profiles.into_iter()
        .map(|item| Account::from_profile(
            &authority,
            &media_server,
            item.profile,
        ))
        .collect();
    let response = get_paginated_response(
        &base_url,
        &request_uri,
        accounts,
        maybe_last_id,
    );
    Ok(response)
}

#[post("/{group_id}/membership_requests/accept")]
async fn group_membership_request_accept_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
    request_form: web::Json<MembershipRequestForm>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    // TODO: allow to approve requests in remote groups too
    let group = get_group_account_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let follow_request = get_follow_request_by_participants(
        db_client,
        request_form.member_id,
        group.id,
    ).await?;
    let instance = config.instance();
    let authority = Authority::from(&instance);
    let member = accept_and_add_follower(
        authority.root(),
        db_client,
        follow_request.id,
    ).await?;
    // Send `Accept` to requestor
    // TODO: send it to all members (followers)
    let member_actor_data = get_actor_data(authority.root(), &member);
    let activity_id =
        group_membership_request_activity_id(authority.root(), &follow_request);
    prepare_accept_follow(
        db_client,
        &instance,
        &group,
        &member_actor_data,
        &activity_id,
    ).await?.enqueue(db_client).await?;
    let empty = serde_json::json!({});
    Ok(HttpResponse::NoContent().json(empty))
}

#[post("/{group_id}/membership_requests/reject")]
async fn group_membership_request_reject_view(
    auth: BearerAuth,
    config: web::Data<Config>,
    db_pool: web::Data<DatabaseConnectionPool>,
    group_id: web::Path<Uuid>,
    request_form: web::Json<MembershipRequestForm>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &mut **get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    // TODO: allow to approve requests in remote groups too
    let group = get_group_account_by_id(db_client, *group_id).await?;
    if !can_manage_group(
        db_client,
        current_user.id,
        group.id,
    ).await? {
        return Err(MastodonError::PermissionError);
    };
    let requestor =
        get_profile_by_id(db_client, request_form.member_id).await?;
    let follow_request = get_follow_request_by_participants(
        db_client,
        request_form.member_id,
        group.id,
    ).await?;
    follow_request_rejected(db_client, follow_request.id).await?;
    let instance = config.instance();
    let authority = Authority::from(&instance);
    let requestor_actor_data = get_actor_data(authority.root(), &requestor);
    let activity_id =
        group_membership_request_activity_id(authority.root(), &follow_request);
    prepare_reject_follow(
        db_client,
        &instance,
        &group,
        &requestor_actor_data,
        &activity_id,
    ).await?.enqueue(db_client).await?;
    let empty = serde_json::json!({});
    Ok(HttpResponse::NoContent().json(empty))
}

pub fn group_api_scope() -> Scope {
    web::scope("/v1/groups")
        .service(create_group_view)
        .service(get_followed_groups_view)
        .service(get_group_source)
        .service(update_group_view)
        .service(delete_group_view)
        .service(group_members_view)
        .service(remove_group_member_view)
        .service(group_followers_view)
        .service(group_membership_requests_view)
        .service(group_membership_request_accept_view)
        .service(group_membership_request_reject_view)
}
