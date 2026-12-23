use std::collections::HashMap;

use apx_core::{
    crypto::{
        eddsa::{
            ed25519_public_key_from_secret_key,
            ed25519_secret_key_from_bytes,
            Ed25519SecretKey,
        },
        rsa::{
            rsa_public_key_to_pkcs1_der,
            rsa_secret_key_from_pkcs1_der,
            rsa_secret_key_to_pkcs1_der,
            RsaPublicKey,
            RsaSecretKey,
        },
    },
    json_signatures::create::{
        is_object_signed,
        sign_object,
        JsonSignatureError,
    },
    url::{
        hostname::is_onion,
        http_url_whatwg::get_hostname,
    },
};
use apx_sdk::{
    agent::FederationAgent,
    deliver::{send_object, DelivererError},
};
use futures::{
    stream::FuturesUnordered,
    StreamExt,
};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{Error as DeserializerError},
    ser::{Error as _},
};
use serde_json::{Value as JsonValue};

use mitra_config::Instance;
use mitra_models::{
    accounts::types::{ManagedAccount, NomadicAccountDetailed},
    profiles::types::{DbActor, PublicKeyType},
};

use crate::{
    agent::build_federation_agent_with_key,
    authority::Authority,
    identifiers::{
        local_actor_id_canonical,
        local_actor_key_id,
    },
    utils::db_ap_url_to_http_url,
};

const HTTP_410_GONE: u16 = 410;

fn deserialize_rsa_secret_key<'de, D>(
    deserializer: D,
) -> Result<RsaSecretKey, D::Error>
    where D: Deserializer<'de>
{
    let secret_key_der = Vec::deserialize(deserializer)?;
    let secret_key = rsa_secret_key_from_pkcs1_der(&secret_key_der)
        .map_err(DeserializerError::custom)?;
    Ok(secret_key)
}

fn serialize_rsa_secret_key<S>(
    secret_key: &RsaSecretKey,
    serializer: S,
) -> Result<S::Ok, S::Error>
    where S: Serializer,
{
    let secret_key_der = rsa_secret_key_to_pkcs1_der(secret_key)
        .map_err(S::Error::custom)?;
    Vec::serialize(&secret_key_der, serializer)
}

fn deserialize_ed25519_secret_key<'de, D>(
    deserializer: D,
) -> Result<Ed25519SecretKey, D::Error>
    where D: Deserializer<'de>
{
    let secret_key_bytes: Vec<u8> = Vec::deserialize(deserializer)?;
    let secret_key = ed25519_secret_key_from_bytes(&secret_key_bytes)
        .map_err(DeserializerError::custom)?;
    Ok(secret_key)
}

fn serialize_ed25519_secret_key<S>(
    secret_key: &Ed25519SecretKey,
    serializer: S,
) -> Result<S::Ok, S::Error>
    where S: Serializer,
{
    Ed25519SecretKey::serialize(secret_key, serializer)
}

// Represents a signer
#[derive(Clone, Deserialize, Serialize)]
pub struct Sender {
    // This key is used for HTTP signatures
    #[serde(
        alias = "rsa_private_key",
        deserialize_with = "deserialize_rsa_secret_key",
        serialize_with = "serialize_rsa_secret_key",
    )]
    rsa_secret_key: RsaSecretKey,
    rsa_key_id: String,
    // This key is used for integrity proofs
    #[serde(
        alias = "ed25519_private_key",
        deserialize_with = "deserialize_ed25519_secret_key",
        serialize_with = "serialize_ed25519_secret_key",
    )]
    ed25519_secret_key: Ed25519SecretKey,
    ed25519_key_id: String,
}

impl Sender {
    pub fn from_account(
        authority: &Authority,
        account: &impl ManagedAccount,
    ) -> Self {
        let actor_id = local_actor_id_canonical(
            authority.root(),
            account.profile().id,
            &account.profile().username,
        ).to_string();
        let rsa_key_id = local_actor_key_id(
            &actor_id,
            PublicKeyType::RsaPkcs1,
        );
        #[cfg(not(feature = "mini"))]
        let ed25519_key_id = local_actor_key_id(
            &actor_id,
            PublicKeyType::Ed25519,
        );
        #[cfg(feature = "mini")]
        let ed25519_key_id = {
            let did_key = authority.as_did_key()
                .expect("authority should be key-based");
            did_key.verification_method_id()
        };
        Self {
            rsa_secret_key: account.rsa_secret_key().clone(),
            rsa_key_id: rsa_key_id,
            ed25519_secret_key: account.ed25519_secret_key(),
            ed25519_key_id: ed25519_key_id,
        }
    }

    // Returns None if the registered secret key doesn't correspond to
    // any of public keys associated with the actor
    pub fn from_nomadic_account(
        instance_uri: &str,
        account: &NomadicAccountDetailed,
    ) -> Option<Self> {
        let rsa_public_key = RsaPublicKey::from(&account.rsa_secret_key);
        let rsa_public_key_der = rsa_public_key_to_pkcs1_der(&rsa_public_key)
            .expect("RSA key should be serializable");
        let rsa_key_id = &account.profile.public_keys
            .find_by_value(&rsa_public_key_der)?
            .id;
        let http_rsa_key_id = db_ap_url_to_http_url(rsa_key_id, instance_uri)
            .expect("RSA key ID should be valid");
        let ed25519_public_key =
            ed25519_public_key_from_secret_key(&account.ed25519_secret_key);
        let ed25519_key_id = &account.profile.public_keys
            .find_by_value(ed25519_public_key.as_bytes())?
            .id;
        let http_ed25519_key_id = db_ap_url_to_http_url(ed25519_key_id, instance_uri)
            .expect("RSA key ID should be valid");
        let sender = Self {
            rsa_secret_key: account.rsa_secret_key.clone(),
            rsa_key_id: http_rsa_key_id,
            ed25519_secret_key: account.ed25519_secret_key,
            ed25519_key_id: http_ed25519_key_id,
        };
        Some(sender)
    }

    pub fn into_agent(self, instance: &Instance) -> FederationAgent {
        build_federation_agent_with_key(
            instance,
            self.rsa_secret_key,
            self.rsa_key_id,
        )
    }
}

/// Represents delivery to a single inbox
#[derive(Clone, Deserialize, Serialize)]
pub struct Recipient {
    // Canonical actor ID
    pub id: String,
    // HTTP URI of inbox/outbox endpoint
    pub inbox: String,

    pub is_primary: bool,

    pub is_delivered: bool,

    // This flag is set after first failed delivery attempt
    // if the recipient had prior unreachable status.
    pub is_unreachable: bool,

    // This flag is set if inbox is 410 Gone
    pub is_gone: bool,
}

impl Recipient {
    pub fn new(actor_id: &str, inbox: &str) -> Self {
        Self {
            id: actor_id.to_owned(),
            inbox: inbox.to_owned(),
            is_primary: false,
            is_delivered: false,
            is_unreachable: false,
            is_gone: false,
        }
    }

    pub fn for_inbox(actor: &DbActor) -> Vec<Self> {
        let mut recipients = vec![];
        if actor.is_portable() {
            for gateway in &actor.gateways {
                let http_actor_inbox = db_ap_url_to_http_url(&actor.inbox, gateway)
                    .expect("actor inbox URL should be valid");
                let recipient = Self::new(&actor.id, &http_actor_inbox);
                recipients.push(recipient);
            };
        } else {
            let recipient = Self::new(&actor.id, &actor.inbox);
            recipients.push(recipient);
        };
        recipients
    }

    pub fn is_finished(&self) -> bool {
        self.is_delivered || self.is_unreachable
    }
}

pub(super) fn sign_activity(
    sender: &Sender,
    activity: JsonValue,
) -> Result<JsonValue, JsonSignatureError> {
    let activity_signed = if is_object_signed(&activity) {
        log::warn!("activity is already signed");
        activity
    } else {
        #[cfg(feature = "mini")]
        let activity = if activity["object"].is_object() {
            let object = &activity["object"];
            if is_object_signed(object) {
                log::warn!("object is already signed");
                activity
            } else {
                let object_signed = sign_object(
                    &sender.ed25519_secret_key,
                    &sender.ed25519_key_id,
                    object,
                )?;
                let mut activity_clone = activity.clone();
                activity_clone["object"] = object_signed;
                activity_clone
            }
        } else {
            activity
        };
        sign_object(
            &sender.ed25519_secret_key,
            &sender.ed25519_key_id,
            &activity,
        )?
    };
    Ok(activity_signed)
}

fn truncate_response(body: &str, limit: usize) -> String {
    body.chars()
        .filter(|chr| *chr != '\n' && *chr != '\r')
        .take(limit)
        .collect()
}

pub(super) async fn deliver_activity_worker(
    instance: Instance,
    sender: Sender,
    activity: JsonValue,
    recipients: &mut [Recipient],
) -> Result<(), DelivererError> {
    assert!(instance.federation.enabled);

    let mut deliveries = vec![];
    let mut sent = vec![];

    for (index, recipient) in recipients.iter().enumerate() {
        if recipient.is_finished() {
            continue;
        };
        let hostname = get_hostname(&recipient.inbox)?.to_string();
        deliveries.push((index, hostname, recipient.inbox.clone()));
    };

    let agent = sender.into_agent(&instance);
    let mut delivery_pool = FuturesUnordered::new();
    let mut delivery_pool_state: HashMap<usize, &String> = HashMap::new();

    loop {
        for (index, hostname, inbox) in deliveries.iter() {
            // Add deliveries to the pool until it is full
            if delivery_pool_state.len() == instance.federation.deliverer_pool_size {
                break;
            };
            if sent.contains(index) {
                // Already queued
                continue;
            };
            if delivery_pool_state.values()
                .any(|current_hostname| current_hostname == &hostname)
            {
                // Another delivery to instance is in progress
                continue;
            };
            if is_onion(hostname) && delivery_pool_state.values()
                .any(|current_hostname| is_onion(current_hostname))
            {
                // Don't deliver to more than one onion at a time.
                // Simultaneous requests frequently fail.
                continue;
            };
            // Deliver activities concurrently
            let future = async {
                let result = send_object(
                    &agent,
                    inbox,
                    &activity,
                    &[],
                ).await;
                (*index, result)
            };
            delivery_pool.push(future);
            delivery_pool_state.insert(*index, hostname);
            sent.push(*index);
        };
        // Await one delivery at a time
        if let Some((index, result)) = delivery_pool.next().await {
            delivery_pool_state.remove(&index)
                .expect("delivery should be tracked by pool state");
            let recipient = recipients.get_mut(index)
                .expect("index should not be out of bounds");
            match result {
                Ok(response) => {
                    assert!(response.status.is_success());
                    let response_text = truncate_response(
                        &response.body,
                        instance.federation.deliverer_log_response_length,
                    );
                    log::info!(
                        "delivered activity to {}: [{}] {}",
                        recipient.inbox,
                        response.status.as_str(),
                        response_text,
                    );
                    recipient.is_delivered = true;
                },
                Err(error) => {
                    // To be retried
                    let error_message = match error {
                        DelivererError::HttpError(ref response) => {
                            if response.status == HTTP_410_GONE {
                                // Inbox deleted
                                recipient.is_gone = true;
                            };
                            let response_text = truncate_response(
                                &response.body,
                                instance.federation.deliverer_log_response_length,
                            );
                            format!(
                                "{}: [{}] {}",
                                error,
                                response.status.as_str(),
                                response_text,
                            )
                        },
                        _ => error.to_string(),
                    };
                    log::warn!(
                        "failed to deliver activity to {}: {}",
                        recipient.inbox,
                        error_message,
                    );
                },
            };
        };
        if delivery_pool_state.is_empty() &&
            deliveries.iter().all(|(index, ..)| sent.contains(index))
        {
            // No deliveries left, exit
            let closed_pool: Vec<_> = delivery_pool.collect().await;
            assert!(closed_pool.is_empty());
            break;
        };
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use apx_core::{
        crypto::{
            eddsa::generate_weak_ed25519_key,
            rsa::generate_weak_rsa_key,
        },
        url::http_uri::HttpUri,
    };
    use uuid::uuid;
    use mitra_models::{
        accounts::types::UserAccountDetailed,
        profiles::types::DbActorProfile,
    };
    use super::*;

    #[test]
    fn test_sender_from_account() {
        let authority = Authority::server_unchecked("https://social.example");
        let account = UserAccountDetailed::default();
        let sender = Sender::from_account(&authority, &account);
        assert_eq!(sender.rsa_key_id, "https://social.example/users/test#main-key");
        assert_eq!(sender.ed25519_key_id, "https://social.example/users/test#ed25519-key");
    }

    #[test]
    fn test_sender_from_account_key_authority() {
        let secret_key = generate_weak_ed25519_key();
        let server_uri = HttpUri::parse("https://social.example").unwrap();
        let authority = Authority::key_with_gateway(&secret_key, &server_uri);
        let account = {
            let mut profile = DbActorProfile::default();
            profile.id = uuid!("cb26ed69-a6e9-47e3-8bf2-bbb26d06d1fb");
            UserAccountDetailed::for_test(profile)
        };
        let sender = Sender::from_account(&authority, &account);
        assert_eq!(sender.rsa_key_id, "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/cb26ed69-a6e9-47e3-8bf2-bbb26d06d1fb#main-key");
        assert_eq!(sender.ed25519_key_id, "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/cb26ed69-a6e9-47e3-8bf2-bbb26d06d1fb#ed25519-key");
    }

    #[test]
    fn test_sender_serialization_deserialization() {
        let rsa_secret_key = generate_weak_rsa_key().unwrap();
        let ed25519_secret_key = generate_weak_ed25519_key();
        let sender = Sender {
            rsa_secret_key: rsa_secret_key.clone(),
            rsa_key_id: "https://social.example/rsa-key".to_string(),
            ed25519_secret_key: ed25519_secret_key,
            ed25519_key_id: "https://social.example/ed25519-key".to_string(),
        };
        let value = serde_json::to_value(sender).unwrap();
        let sender: Sender = serde_json::from_value(value).unwrap();
        assert_eq!(sender.rsa_secret_key, rsa_secret_key);
        assert_eq!(sender.ed25519_secret_key, ed25519_secret_key);
    }
}
