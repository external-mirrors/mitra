use apx_core::{
    caip2::{Namespace as ChainNamespace},
    caip10::{AccountId as ChainAccountId},
    crypto::rsa::rsa_secret_key_to_pkcs1_der,
    did::Did,
};
use chrono::{DateTime, Utc};
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use crate::{
    database::{
        catch_unique_violation,
        DatabaseClient,
        DatabaseError,
        DatabaseTypeError,
    },
    profiles::{
        queries::create_profile,
        types::{
            ActorType,
            DbActorProfile,
            MentionPolicy,
            ProfileCreateData,
            WebfingerHostname,
        },
    },
};

use super::types::{
    AccountAdminInfo,
    AutomatedAccount,
    AutomatedAccountData,
    AutomatedAccountDetailed,
    AutomatedAccountType,
    BoxedManagedAccount,
    ClientConfig,
    DbClientConfig,
    InviteCode,
    NomadicAccount,
    NomadicAccountData,
    NomadicAccountDetailed,
    Role,
    SharedClientConfig,
    UserAccount,
    UserAccountDetailed,
    UserCreateData,
};
use super::utils::generate_invite_code;

pub async fn create_invite_code(
    db_client: &impl DatabaseClient,
    note: Option<&str>,
) -> Result<String, DatabaseError> {
    let invite_code = generate_invite_code();
    db_client.execute(
        "
        INSERT INTO user_invite_code (code, note)
        VALUES ($1, $2)
        ",
        &[&invite_code, &note],
    ).await?;
    Ok(invite_code)
}

pub async fn get_invite_codes(
    db_client: &impl DatabaseClient,
) -> Result<Vec<InviteCode>, DatabaseError> {
    let rows = db_client.query(
        "
        SELECT user_invite_code
        FROM user_invite_code
        WHERE used = FALSE
        ",
        &[],
    ).await?;
    let codes = rows.iter()
        .map(|row| row.try_get("user_invite_code"))
        .collect::<Result<_, _>>()?;
    Ok(codes)
}

pub async fn is_valid_invite_code(
    db_client: &impl DatabaseClient,
    invite_code: &str,
) -> Result<bool, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT 1 FROM user_invite_code
        WHERE code = $1 AND used = FALSE
        ",
        &[&invite_code],
    ).await?;
    Ok(maybe_row.is_some())
}

async fn use_invite_code(
    db_client: &impl DatabaseClient,
    invite_code: &str,
) -> Result<(), DatabaseError> {
    let updated_count = db_client.execute(
        "
        UPDATE user_invite_code
        SET used = TRUE
        WHERE code = $1 AND used = FALSE
        ",
        &[&invite_code],
    ).await?;
    if updated_count == 0 {
        return Err(DatabaseError::NotFound("invite code"));
    };
    Ok(())
}

async fn check_local_username_unique(
    db_client: &impl DatabaseClient,
    username: &str,
) -> Result<(), DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT 1
        FROM actor_profile
        WHERE
            (
                user_id IS NOT NULL
                OR automated_account_id IS NOT NULL
                OR portable_user_id IS NOT NULL
            )
            AND actor_profile.username ILIKE $1
        LIMIT 1
        ",
        &[&username],
    ).await?;
    if maybe_row.is_some() {
        return Err(DatabaseError::AlreadyExists("user"));
    };
    Ok(())
}

pub async fn create_user(
    db_client: &mut impl DatabaseClient,
    user_data: UserCreateData,
) -> Result<UserAccountDetailed, DatabaseError> {
    user_data.check_consistency()?;
    let mut transaction = db_client.transaction().await?;
    // Prevent changes to actor_profile table
    transaction.execute(
        "LOCK TABLE actor_profile IN EXCLUSIVE MODE",
        &[],
    ).await?;
    // Ensure there are no local accounts with a similar name
    check_local_username_unique(&transaction, &user_data.username).await?;
    // Use invite code
    if let Some(ref invite_code) = user_data.invite_code {
        use_invite_code(&transaction, invite_code).await?;
    };
    // Create profile
    let profile_data = ProfileCreateData {
        id: user_data.id,
        actor_type: ActorType::Person,
        username: user_data.username.clone(),
        hostname: None,
        webfinger_hostname: WebfingerHostname::Local,
        display_name: None,
        bio: None,
        bio_source: None,
        avatar: None,
        banner: None,
        #[cfg(feature = "mini")]
        manually_approves_followers: true,
        #[cfg(not(feature = "mini"))]
        manually_approves_followers: false,
        mention_policy: MentionPolicy::None,
        public_keys: vec![],
        identity_proofs: vec![],
        payment_options: vec![],
        extra_fields: vec![],
        aliases: vec![],
        emojis: vec![],
        actor_json: None,
    };
    let db_profile = create_profile(&mut transaction, profile_data).await?;
    // Create user
    let row = transaction.query_one(
        "
        INSERT INTO user_account (
            id,
            password_digest,
            login_address_ethereum,
            login_address_monero,
            rsa_private_key,
            ed25519_private_key,
            invite_code,
            user_role
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING user_account
        ",
        &[
            &db_profile.id,
            &user_data.password_digest,
            &user_data.login_address_ethereum,
            &user_data.login_address_monero,
            &user_data.rsa_secret_key,
            &user_data.ed25519_secret_key,
            &user_data.invite_code,
            &user_data.role,
        ],
    ).await.map_err(catch_unique_violation("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    // Create reverse FK
    let row = transaction.query_one(
        "
        UPDATE actor_profile
        SET user_id = actor_profile.id
        WHERE id = $1
        RETURNING actor_profile
        ",
        &[&db_profile.id],
    ).await?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    transaction.commit().await?;
    Ok(user)
}

pub async fn set_user_password(
    db_client: &impl DatabaseClient,
    user_id: Uuid,
    password_digest: &str,
) -> Result<(), DatabaseError> {
    let updated_count = db_client.execute(
        "
        UPDATE user_account SET password_digest = $1
        WHERE id = $2
        ",
        &[&password_digest, &user_id],
    ).await?;
    if updated_count == 0 {
        return Err(DatabaseError::NotFound("user"));
    };
    Ok(())
}

pub async fn set_user_role(
    db_client: &impl DatabaseClient,
    user_id: Uuid,
    role: Role,
) -> Result<(), DatabaseError> {
    let updated_count = db_client.execute(
        "
        UPDATE user_account SET user_role = $1
        WHERE id = $2
        ",
        &[&role, &user_id],
    ).await?;
    if updated_count == 0 {
        return Err(DatabaseError::NotFound("user"));
    };
    Ok(())
}

pub async fn update_client_config(
    db_client: &impl DatabaseClient,
    user_id: Uuid,
    client_name: &str,
    client_config_value: &JsonValue,
) -> Result<ClientConfig, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        UPDATE user_account
        SET client_config = jsonb_set(client_config, ARRAY[$1], $2, true)
        WHERE id = $3
        RETURNING client_config
        ",
        &[&client_name, &client_config_value, &user_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let client_config: DbClientConfig = row.try_get("client_config")?;
    Ok(client_config.into_inner())
}

pub async fn set_shared_client_config(
    db_client: &impl DatabaseClient,
    account_id: Uuid,
    client_config: SharedClientConfig,
) -> Result<SharedClientConfig, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        UPDATE user_account
        SET shared_client_config = $2
        WHERE id = $1
        RETURNING shared_client_config
        ",
        &[&account_id, &client_config],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user account"))?;
    let client_config = row.try_get("shared_client_config")?;
    Ok(client_config)
}

pub async fn get_user_by_id(
    db_client: &impl DatabaseClient,
    user_id: Uuid,
) -> Result<UserAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE id = $1
        ",
        &[&user_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    Ok(user)
}

pub async fn get_user_by_name(
    db_client: &impl DatabaseClient,
    username: &str,
) -> Result<UserAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE actor_profile.username = $1
        ",
        &[&username],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    Ok(user)
}

pub async fn get_user_by_login_address(
    db_client: &impl DatabaseClient,
    account_id: &ChainAccountId,
) -> Result<UserAccountDetailed, DatabaseError> {
    let column_name = match account_id.chain_id.namespace() {
        ChainNamespace::Eip155 => "login_address_ethereum",
        ChainNamespace::Monero => "login_address_monero",
    };
    let statement = format!(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE {column_name} = $1
        ",
        column_name=column_name,
    );
    let maybe_row = db_client.query_opt(
        &statement,
        &[&account_id.address],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    Ok(user)
}

pub async fn get_user_by_did(
    db_client: &impl DatabaseClient,
    did: &Did,
) -> Result<UserAccountDetailed, DatabaseError> {
    // DIDs must be locally unique
    let maybe_row = db_client.query_opt(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE
            EXISTS (
                SELECT 1
                FROM jsonb_array_elements(actor_profile.identity_proofs) AS proof
                WHERE proof ->> 'issuer' = $1
            )
        ",
        &[&did.to_string()],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    Ok(user)
}

#[expect(dead_code)]
async fn get_user_by_identity_key(
    db_client: &impl DatabaseClient,
    identity_key: &str,
) -> Result<UserAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE actor_profile.identity_key = $1
        ",
        &[&identity_key],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_user: UserAccount = row.try_get("user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let user = UserAccountDetailed::new(db_user, db_profile)?;
    Ok(user)
}

pub async fn get_users_by_role(
    db_client: &impl DatabaseClient,
    role: Role,
) -> Result<Vec<Uuid>, DatabaseError> {
    let rows = db_client.query(
        "
        SELECT actor_profile.id
        FROM user_account
        JOIN actor_profile USING (id)
        WHERE user_account.user_role = $1
        ",
        &[&role],
    ).await?;
    let users = rows.iter()
        .map(|row| row.try_get("id"))
        .collect::<Result<_, _>>()?;
    Ok(users)
}

pub async fn get_admin_user(
    db_client: &impl DatabaseClient,
) -> Result<Option<UserAccountDetailed>, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT user_account, actor_profile
        FROM user_account JOIN actor_profile USING (id)
        WHERE user_role = $1
        ORDER BY actor_profile.created_at DESC
        LIMIT 1
        ",
        &[&Role::Admin],
    ).await?;
    let maybe_user = match maybe_row {
        Some(row) => {
            let db_user: UserAccount = row.try_get("user_account")?;
            let db_profile: DbActorProfile = row.try_get("actor_profile")?;
            let user = UserAccountDetailed::new(db_user, db_profile)?;
            Some(user)
        },
        None => None,
    };
    Ok(maybe_user)
}

pub async fn get_user_count(
    db_client: &impl DatabaseClient,
) -> Result<i64, DatabaseError> {
    let row = db_client.query_one(
        "SELECT count(user_account) FROM user_account",
        &[],
    ).await?;
    let count = row.try_get("count")?;
    Ok(count)
}

pub async fn get_active_user_count(
    db_client: &impl DatabaseClient,
    not_before: DateTime<Utc>,
) -> Result<i64, DatabaseError> {
    let row = db_client.query_one(
        "
        SELECT count(DISTINCT user_account)
        FROM user_account
        JOIN oauth_token ON (oauth_token.owner_id = user_account.id)
        WHERE oauth_token.created_at > $1
        ",
        &[&not_before],
    ).await?;
    let count = row.try_get("count")?;
    Ok(count)
}

pub async fn create_automated_account(
    db_client: &mut impl DatabaseClient,
    account_data: AutomatedAccountData,
) -> Result<AutomatedAccountDetailed, DatabaseError> {
    let mut transaction = db_client.transaction().await?;
    // Prevent changes to actor_profile table
    transaction.execute(
        "LOCK TABLE actor_profile IN EXCLUSIVE MODE",
        &[],
    ).await?;
    // Ensure there are no local accounts with a similar name
    check_local_username_unique(&transaction, &account_data.username).await?;
    // Create profile
    let profile_data = ProfileCreateData {
        id: None,
        actor_type: match account_data.account_type {
            AutomatedAccountType::Group => ActorType::Group,
            _ => ActorType::Automated,
        },
        username: account_data.username.clone(),
        hostname: None,
        webfinger_hostname: WebfingerHostname::Local,
        display_name: None,
        bio: account_data.bio,
        bio_source: account_data.bio_source,
        avatar: None,
        banner: None,
        manually_approves_followers: account_data.manually_approves_followers,
        mention_policy: MentionPolicy::None,
        public_keys: vec![],
        identity_proofs: vec![],
        payment_options: vec![],
        extra_fields: vec![],
        aliases: vec![],
        emojis: account_data.emojis,
        actor_json: None,
    };
    let db_profile = create_profile(&mut transaction, profile_data).await?;
    // Create account
    let rsa_secret_key_der =
        rsa_secret_key_to_pkcs1_der(&account_data.rsa_secret_key)
            .map_err(|_| DatabaseTypeError)?;
    let row = transaction.query_one(
        "
        INSERT INTO automated_account (
            id,
            account_type,
            rsa_secret_key,
            ed25519_secret_key
        )
        VALUES ($1, $2, $3, $4)
        RETURNING automated_account
        ",
        &[
            &db_profile.id,
            &account_data.account_type,
            &rsa_secret_key_der,
            &account_data.ed25519_secret_key,
        ],
    ).await.map_err(catch_unique_violation("automated account"))?;
    let db_account: AutomatedAccount = row.try_get("automated_account")?;
    // Create reverse FK
    let row = transaction.query_one(
        "
        UPDATE actor_profile
        SET automated_account_id = actor_profile.id
        WHERE id = $1
        RETURNING actor_profile
        ",
        &[&db_profile.id],
    ).await?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = AutomatedAccountDetailed::new(db_account, db_profile)?;
    transaction.commit().await?;
    Ok(account)
}

pub async fn get_anonymous_system_account_id(
    db_client: &impl DatabaseClient,
) -> Result<Option<Uuid>, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT id
        FROM automated_account
        WHERE account_type = $1
        ",
        &[&AutomatedAccountType::Anonymous],
    ).await?;
    let Some(row) = maybe_row else {
        return Ok(None);
    };
    let account_id = row.try_get("id")?;
    Ok(Some(account_id))
}

pub async fn get_group_account_by_id(
    db_client: &impl DatabaseClient,
    account_id: Uuid,
) -> Result<AutomatedAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT automated_account, actor_profile
        FROM automated_account JOIN actor_profile USING (id)
        WHERE id = $1 AND account_type = $2
        ",
        &[&account_id, &AutomatedAccountType::Group],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("account"))?;
    let account = AutomatedAccountDetailed::try_from(&row)?;
    Ok(account)
}

pub async fn get_managed_account_by_id(
    db_client: &impl DatabaseClient,
    account_id: Uuid,
) -> Result<BoxedManagedAccount, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT
            user_account,
            automated_account,
            actor_profile
        FROM actor_profile
        LEFT JOIN user_account USING (id)
        LEFT JOIN automated_account USING (id)
        WHERE actor_profile.id = $1
        ",
        &[&account_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("account"))?;
    let account = BoxedManagedAccount::try_from(&row)?;
    Ok(account)
}

pub async fn get_managed_account_by_username(
    db_client: &impl DatabaseClient,
    username: &str,
) -> Result<BoxedManagedAccount, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT
            user_account,
            automated_account,
            actor_profile
        FROM actor_profile
        LEFT JOIN user_account USING (id)
        LEFT JOIN automated_account USING (id)
        WHERE actor_profile.acct = $1
        ",
        &[&username],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("account"))?;
    let account = BoxedManagedAccount::try_from(&row)?;
    Ok(account)
}

pub async fn create_nomadic_account(
    db_client: &mut impl DatabaseClient,
    account_data: NomadicAccountData,
) -> Result<NomadicAccountDetailed, DatabaseError> {
    let transaction = db_client.transaction().await?;
    let row = transaction.query_one(
        "
        SELECT username
        FROM actor_profile
        WHERE id = $1
        FOR UPDATE
        ",
        &[&account_data.profile_id],
    ).await?;
    let username: String = row.try_get("username")?;
    // Ensure there are no local accounts with a similar name
    check_local_username_unique(&transaction, &username).await?;
    // Use invite code
    if let Some(ref invite_code) = account_data.invite_code {
        use_invite_code(&transaction, invite_code).await?;
    };
    // Create user
    let rsa_secret_key_der =
        rsa_secret_key_to_pkcs1_der(&account_data.rsa_secret_key)
            .map_err(|_| DatabaseTypeError)?;
    let row = transaction.query_one(
        "
        INSERT INTO portable_user_account (
            id,
            rsa_secret_key,
            ed25519_secret_key,
            invite_code
        )
        VALUES ($1, $2, $3, $4)
        RETURNING portable_user_account
        ",
        &[
            &account_data.profile_id,
            &rsa_secret_key_der,
            &account_data.ed25519_secret_key,
            &account_data.invite_code,
        ],
    ).await.map_err(catch_unique_violation("portable user"))?;
    let db_account: NomadicAccount = row.try_get("portable_user_account")?;
    // Create reverse FK and generate local 'acct'
    let row = transaction.query_one(
        "
        UPDATE actor_profile
        SET
            portable_user_id = actor_profile.id,
            hostname = NULL,
            webfinger_hostname = NULL
        WHERE id = $1
        RETURNING actor_profile
        ",
        &[&account_data.profile_id],
    ).await?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = NomadicAccountDetailed::new(db_account, db_profile)?;
    transaction.commit().await?;
    Ok(account)
}

pub async fn get_nomadic_account_by_id(
    db_client: &impl DatabaseClient,
    account_id: Uuid,
) -> Result<NomadicAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT portable_user_account, actor_profile
        FROM portable_user_account JOIN actor_profile USING (id)
        WHERE id = $1
        ",
        &[&account_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_account: NomadicAccount = row.try_get("portable_user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = NomadicAccountDetailed::new(db_account, db_profile)?;
    Ok(account)
}

pub async fn get_nomadic_account_by_actor_id(
    db_client: &impl DatabaseClient,
    actor_id: &str,
) -> Result<NomadicAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT portable_user_account, actor_profile
        FROM portable_user_account JOIN actor_profile USING (id)
        WHERE actor_profile.actor_id = $1
        ",
        &[&actor_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_account: NomadicAccount = row.try_get("portable_user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = NomadicAccountDetailed::new(db_account, db_profile)?;
    Ok(account)
}

pub async fn get_nomadic_account_by_inbox_id(
    db_client: &impl DatabaseClient,
    collection_id: &str, // canonical
) -> Result<NomadicAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT portable_user_account, actor_profile
        FROM portable_user_account JOIN actor_profile USING (id)
        WHERE actor_profile.actor_json ->> 'inbox' = $1
        ",
        &[&collection_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_account: NomadicAccount = row.try_get("portable_user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = NomadicAccountDetailed::new(db_account, db_profile)?;
    Ok(account)
}

pub async fn get_nomadic_account_by_outbox_id(
    db_client: &impl DatabaseClient,
    collection_id: &str, // canonical
) -> Result<NomadicAccountDetailed, DatabaseError> {
    let maybe_row = db_client.query_opt(
        "
        SELECT portable_user_account, actor_profile
        FROM portable_user_account JOIN actor_profile USING (id)
        WHERE actor_profile.actor_json ->> 'outbox' = $1
        ",
        &[&collection_id],
    ).await?;
    let row = maybe_row.ok_or(DatabaseError::NotFound("user"))?;
    let db_account: NomadicAccount = row.try_get("portable_user_account")?;
    let db_profile: DbActorProfile = row.try_get("actor_profile")?;
    let account = NomadicAccountDetailed::new(db_account, db_profile)?;
    Ok(account)
}

pub async fn get_accounts_for_admin(
    db_client: &impl DatabaseClient,
) -> Result<Vec<AccountAdminInfo>, DatabaseError> {
    let rows = db_client.query(
        "
        SELECT
            actor_profile,
            user_account,
            automated_account.account_type AS automated_account_type,
            portable_user_account.id IS NOT NULL as is_portable,
            max(oauth_token.created_at) AS last_login
        FROM actor_profile
        LEFT JOIN user_account USING (id)
        LEFT JOIN automated_account USING (id)
        LEFT JOIN portable_user_account USING (id)
        LEFT JOIN oauth_token ON (oauth_token.owner_id = user_account.id)
        WHERE
            user_id IS NOT NULL
            OR automated_account_id IS NOT NULL
            OR portable_user_id IS NOT NULL
        GROUP BY
            actor_profile.id,
            user_account.id,
            automated_account.id,
            portable_user_account.id
        ORDER BY actor_profile.created_at DESC
        ",
        &[],
    ).await?;
    let users = rows.iter()
        .map(AccountAdminInfo::try_from)
        .collect::<Result<_, _>>()?;
    Ok(users)
}

#[cfg(test)]
mod tests {
    use apx_core::{
        crypto::{
            eddsa::generate_weak_ed25519_key,
            rsa::generate_weak_rsa_key,
        },
    };
    use serde_json::json;
    use serial_test::serial;
    use crate::{
        accounts::{
            test_utils::{
                create_test_automated_account,
                create_test_user,
                create_test_nomadic_account,
            },
            types::{
                AccountType,
                AuthenticationMethod,
                Role,
            },
        },
        database::test_utils::create_test_database,
        posts::types::Visibility,
        profiles::{
            types::{
                DbActor,
                DbActorKey,
                WebfingerHostname,
            },
        },
    };
    use super::*;

    #[tokio::test]
    #[serial]
    async fn test_create_invite_code() {
        let db_client = &mut create_test_database().await;
        let code = create_invite_code(db_client, Some("test")).await.unwrap();
        assert_eq!(code.len(), 32);
    }

    #[tokio::test]
    #[serial]
    async fn test_create_user() {
        let db_client = &mut create_test_database().await;
        let user_data = UserCreateData {
            username: "myname".to_string(),
            password_digest: Some("test".to_string()),
            ..Default::default()
        };
        let user = create_user(db_client, user_data).await.unwrap();
        assert_eq!(user.profile.username, "myname");
        assert_eq!(user.profile.webfinger_hostname(), WebfingerHostname::Local);
        assert_eq!(user.profile.acct.as_ref().unwrap(), "myname");
        assert!(user.profile.has_user_account());
        assert_eq!(user.password_digest.is_some(), true);
        assert_eq!(user.authentication_methods, vec![AuthenticationMethod::Password]);
        assert_eq!(user.role, Role::NormalUser);
        assert_eq!(user.client_config, ClientConfig::default());
        assert_eq!(user.shared_client_config, SharedClientConfig::default());
    }

    #[tokio::test]
    #[serial]
    async fn test_create_user_impersonation_protection() {
        let db_client = &mut create_test_database().await;
        let user_data = UserCreateData {
            username: "myname".to_string(),
            password_digest: Some("test".to_string()),
            ..Default::default()
        };
        create_user(db_client, user_data).await.unwrap();
        let another_user_data = UserCreateData {
            username: "myName".to_string(),
            password_digest: Some("test".to_string()),
            ..Default::default()
        };
        let result = create_user(db_client, another_user_data).await;
        assert!(matches!(result, Err(DatabaseError::AlreadyExists("user"))));
    }

    #[tokio::test]
    #[serial]
    async fn test_set_user_role() {
        let db_client = &mut create_test_database().await;
        let user_data = UserCreateData {
            username: "test".to_string(),
            password_digest: Some("test".to_string()),
            ..Default::default()
        };
        let user = create_user(db_client, user_data).await.unwrap();
        assert_eq!(user.role, Role::NormalUser);
        set_user_role(db_client, user.id, Role::ReadOnlyUser).await.unwrap();
        let user = get_user_by_id(db_client, user.id).await.unwrap();
        assert_eq!(user.role, Role::ReadOnlyUser);
    }

    #[tokio::test]
    #[serial]
    async fn test_update_client_config() {
        let db_client = &mut create_test_database().await;
        let user_data = UserCreateData {
            username: "test".to_string(),
            password_digest: Some("test".to_string()),
            ..Default::default()
        };
        let user = create_user(db_client, user_data).await.unwrap();
        assert_eq!(user.client_config.is_empty(), true);
        let client_name = "test";
        let client_config_value = json!({"a": 1});
        let client_config = update_client_config(
            db_client,
            user.id,
            client_name,
            &client_config_value,
        ).await.unwrap();
        assert_eq!(
            client_config.get(client_name).unwrap(),
            &client_config_value,
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_set_shared_client_config() {
        let db_client = &mut create_test_database().await;
        let user = create_test_user(db_client, "test").await;
        let mut client_config = user.shared_client_config.clone();
        client_config.default_post_visibility = Visibility::Followers;
        set_shared_client_config(
            db_client,
            user.id,
            client_config,
        ).await.unwrap();
        let user = get_user_by_id(db_client, user.id).await.unwrap();
        assert_eq!(
            user.shared_client_config.default_post_visibility,
            Visibility::Followers,
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_get_admin_user() {
        let db_client = &mut create_test_database().await;
        let maybe_admin = get_admin_user(db_client).await.unwrap();
        assert_eq!(maybe_admin.is_none(), true);

        let user_data = UserCreateData {
            username: "test".to_string(),
            password_digest: Some("test".to_string()),
            role: Role::Admin,
            ..Default::default()
        };
        let user = create_user(db_client, user_data).await.unwrap();
        let maybe_admin = get_admin_user(db_client).await.unwrap();
        assert_eq!(maybe_admin.unwrap().id, user.id);
    }

    #[tokio::test]
    #[serial]
    async fn test_create_automated_account() {
        let db_client = &mut create_test_database().await;
        let account_data = AutomatedAccountData {
            username: "myname".to_string(),
            bio: None,
            bio_source: None,
            emojis: vec![],
            manually_approves_followers: false,
            account_type: AutomatedAccountType::Anonymous,
            rsa_secret_key: generate_weak_rsa_key().unwrap(),
            ed25519_secret_key: generate_weak_ed25519_key(),
        };
        let account = create_automated_account(
            db_client,
            account_data,
        ).await.unwrap();

        assert_eq!(account.account_type, AutomatedAccountType::Anonymous);
        let profile = account.profile;
        assert_eq!(profile.actor_type, ActorType::Automated);
        assert_eq!(profile.username, "myname");
        assert_eq!(profile.webfinger_hostname(), WebfingerHostname::Local);
        assert_eq!(profile.acct.as_ref().unwrap(), "myname");
        assert!(!profile.has_user_account());

        let maybe_account_id =
            get_anonymous_system_account_id(db_client).await.unwrap();
        assert_eq!(maybe_account_id.unwrap(), account.id);
    }

    #[tokio::test]
    #[serial]
    async fn test_create_nomadic_account() {
        let db_client = &mut create_test_database().await;
        let profile_data = ProfileCreateData {
            username: "test".to_string(),
            hostname: None,
            webfinger_hostname: WebfingerHostname::Unknown,
            public_keys: vec![DbActorKey::default()],
            actor_json: Some(DbActor {
                id: "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor".to_string(),
                gateways: vec!["https://gateway.example".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let profile = create_profile(db_client, profile_data).await.unwrap();
        profile.check_consistency().unwrap();
        assert_eq!(profile.webfinger_hostname(), WebfingerHostname::Unknown);
        assert_eq!(profile.acct, None);
        let rsa_secret_key = generate_weak_rsa_key().unwrap();
        let ed25519_secret_key = generate_weak_ed25519_key();
        let invite_code =
            create_invite_code(db_client, Some("test")).await.unwrap();
        let account_data = NomadicAccountData {
            profile_id: profile.id,
            rsa_secret_key: rsa_secret_key.clone(),
            ed25519_secret_key: ed25519_secret_key,
            invite_code: Some(invite_code),
        };
        let account = create_nomadic_account(db_client, account_data).await.unwrap();
        assert_eq!(account.id, profile.id);
        assert_eq!(account.rsa_secret_key, rsa_secret_key);
        assert_eq!(account.ed25519_secret_key, ed25519_secret_key);
        assert!(account.profile.has_portable_account());
        assert_eq!(account.profile.webfinger_hostname(), WebfingerHostname::Local);
        assert_eq!(account.profile.acct.unwrap(), "test");
    }

    #[tokio::test]
    #[serial]
    async fn test_get_nomadic_account_by() {
        let db_client = &mut create_test_database().await;
        let account = create_test_nomadic_account(
            db_client,
            "test",
            "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
        ).await;
        let account_id = account.id;

        let account = get_nomadic_account_by_id(db_client, account_id).await.unwrap();
        assert_eq!(account.id, account_id);

        let account = get_nomadic_account_by_actor_id(
            db_client,
            &account.profile.expect_actor_data().id,
        ).await.unwrap();
        assert_eq!(account.id, account_id);
    }

    #[tokio::test]
    #[serial]
    async fn test_get_accounts_for_admin() {
        let db_client = &mut create_test_database().await;
        let account_1 = create_test_user(db_client, "test").await;
        let account_2 = create_test_nomadic_account(
            db_client,
            "nomad",
            "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor",
        ).await;
        let account_3 = create_test_automated_account(db_client).await;
        let accounts = get_accounts_for_admin(db_client).await.unwrap();
        assert_eq!(accounts.len(), 3);
        let account = &accounts[0];
        assert_eq!(account.account_type, AccountType::Anonymous);
        assert_eq!(account.profile.id, account_3.id);
        assert_eq!(account.role, None);
        let account = &accounts[1];
        assert_eq!(account.account_type, AccountType::Nomadic);
        assert_eq!(account.profile.id, account_2.id);
        assert_eq!(account.role, None);
        let account = &accounts[2];
        assert_eq!(account.account_type, AccountType::User);
        assert_eq!(account.profile.id, account_1.id);
        assert_eq!(account.role, Some(Role::NormalUser));
        assert_eq!(account.authentication_methods, vec![AuthenticationMethod::Password]);
    }
}
