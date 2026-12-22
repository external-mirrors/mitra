use actix_web::{
    get,
    post,
    web,
    HttpResponse,
    Scope,
};
use actix_web_httpauth::extractors::bearer::BearerAuth;

use mitra_models::{
    accounts::{
        queries::{
            create_invite_code,
            get_invite_codes,
        },
        types::Permission,
    },
    database::{get_database_client, DatabaseConnectionPool},
};

use crate::{
    mastodon_api::{
        auth::get_current_user,
        errors::MastodonError,
    },
};

use super::types::{
    InviteCode,
    InviteCodeForm,
};

#[get("")]
async fn list_invite_codes_view(
    auth: BearerAuth,
    db_pool: web::Data<DatabaseConnectionPool>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &**get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    if !current_user.role.has_permission(Permission::DeleteAnyProfile) {
        return Err(MastodonError::PermissionError);
    };
    let invite_codes = get_invite_codes(db_client).await?;
    let response: Vec<_> = invite_codes
        .into_iter()
        .map(InviteCode::from_db)
        .collect();
    Ok(HttpResponse::Ok().json(response))
}

#[post("")]
async fn create_invite_code_view(
    auth: BearerAuth,
    db_pool: web::Data<DatabaseConnectionPool>,
    form: web::Json<InviteCodeForm>,
) -> Result<HttpResponse, MastodonError> {
    let db_client = &**get_database_client(&db_pool).await?;
    let current_user = get_current_user(db_client, auth.token()).await?;
    if !current_user.role.has_permission(Permission::DeleteAnyProfile) {
        return Err(MastodonError::PermissionError);
    };
    let invite_code = create_invite_code(
        db_client,
        form.note.as_deref(),
    ).await?;
    let response = InviteCode::from_db(invite_code);
    Ok(HttpResponse::Created().json(response))
}

pub fn admin_invite_api_scope() -> Scope {
    web::scope("/v1/admin/invites")
        .service(list_invite_codes_view)
        .service(create_invite_code_view)
}
