use apx_core::{
    crypto::{
        eddsa::{
            generate_ed25519_key,
            generate_weak_ed25519_key,
        },
        rsa::{
            generate_weak_rsa_key,
            rsa_secret_key_to_pkcs8_pem,
        },
    },
};
use uuid::Uuid;

use crate::{
    database::DatabaseClient,
    profiles::{
        test_utils::create_test_remote_profile,
        types::{
            ActorType,
            DbActorProfile,
        },
    },
};

use super::{
    helpers::create_anonymous_account,
    queries::{create_nomadic_account, create_user},
    types::{
        AutomatedAccountDetailed,
        AutomatedAccountType,
        ClientConfig,
        NomadicAccountDetailed,
        NomadicAccountData,
        Role,
        SharedClientConfig,
        UserAccountDetailed,
        UserCreateData,
    },
};

impl Default for UserCreateData {
    fn default() -> Self {
        let rsa_secret_key = generate_weak_rsa_key().unwrap();
        let rsa_secret_key_pem =
            rsa_secret_key_to_pkcs8_pem(&rsa_secret_key).unwrap();
        // Generating unique key for each user to satisfy identity_key
        // uniqueness constraint.
        let ed25519_secret_key = generate_ed25519_key();
        Self {
            id: None,
            username: Default::default(),
            password_digest: None,
            login_address_ethereum: None,
            login_address_monero: None,
            rsa_secret_key: rsa_secret_key_pem,
            ed25519_secret_key: ed25519_secret_key,
            invite_code: None,
            role: Role::default(),
        }
    }
}

pub async fn create_test_user(
    db_client: &mut impl DatabaseClient,
    username: &str,
) -> UserAccountDetailed {
    let user_data = UserCreateData {
        username: username.to_string(),
        password_digest: Some("test".to_string()),
        ..Default::default()
    };
    create_user(db_client, user_data).await.unwrap()
}

pub async fn create_test_automated_account(
    db_client: &mut impl DatabaseClient,
) -> AutomatedAccountDetailed {
    let rsa_secret_key = generate_weak_rsa_key().unwrap();
    let ed25519_secret_key = generate_weak_ed25519_key();
    create_anonymous_account(
        db_client,
        rsa_secret_key,
        ed25519_secret_key,
    ).await.unwrap()
}

pub async fn create_test_nomadic_account(
    db_client: &mut impl DatabaseClient,
    username: &str,
    actor_id: &str,
) -> NomadicAccountDetailed {
    let profile = create_test_remote_profile(
        db_client,
        username,
        "server.local", // local webfinger
        actor_id,
    ).await;
    let account_data = NomadicAccountData {
        profile_id: profile.id,
        rsa_secret_key: generate_weak_rsa_key().unwrap(),
        ed25519_secret_key: generate_weak_ed25519_key(),
        invite_code: None,
    };
    create_nomadic_account(db_client, account_data).await.unwrap()
}

impl Default for UserAccountDetailed {
    fn default() -> Self {
        let id = Uuid::new_v4();
        Self {
            id: id,
            password_digest: None,
            login_address_ethereum: None,
            login_address_monero: None,
            authentication_methods: vec![],
            rsa_secret_key: generate_weak_rsa_key().unwrap(),
            ed25519_secret_key: generate_weak_ed25519_key(),
            role: Role::default(),
            client_config: ClientConfig::default(),
            shared_client_config: SharedClientConfig::default(),
            profile: DbActorProfile {
                id: id,
                user_id: Some(id),
                ..Default::default()
            },
        }
    }
}

impl UserAccountDetailed {
    pub fn for_test(profile: DbActorProfile) -> Self {
        Self {
            id: profile.id,
            profile: profile,
            ..Default::default()
        }
    }
}

impl AutomatedAccountDetailed {
    pub fn group_for_test() -> Self {
        let profile = DbActorProfile {
            actor_type: ActorType::Group,
            ..DbActorProfile::local_for_test("group")
        };
        Self {
            id: profile.id,
            profile,
            account_type: AutomatedAccountType::Group,
            rsa_secret_key: generate_weak_rsa_key().unwrap(),
            ed25519_secret_key: generate_weak_ed25519_key(),
        }
    }
}
