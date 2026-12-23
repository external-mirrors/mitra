use apx_core::crypto::rsa::RsaSecretKey;
use apx_sdk::agent::{FederationAgent, HttpSigner};

use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    profiles::types::PublicKeyType,
};

use super::{
    authority::Authority,
    identifiers::{
        local_actor_id_canonical,
        local_actor_key_id,
        local_instance_actor_id,
    },
};

// Roughly equals to content size limit * collection size limit
// See also: mitra_validators::posts::CONTENT_MAX_SIZE
const RESPONSE_SIZE_LIMIT: usize = 2_000_000;

pub(super) fn build_federation_agent_with_key(
    instance: &Instance,
    signer_key: RsaSecretKey,
    signer_key_id: String,
) -> FederationAgent {
    // Public instances should sign requests
    let maybe_signer = if instance.federation.enabled {
        let signer = HttpSigner::new_rsa(signer_key, signer_key_id);
        Some(signer)
    } else {
        None
    };
    FederationAgent {
        user_agent: instance.user_agent.clone(),
        ssrf_protection_enabled: instance.federation.ssrf_protection_enabled,
        response_size_limit: RESPONSE_SIZE_LIMIT,
        fetcher_timeout: instance.federation.fetcher_timeout,
        deliverer_timeout: instance.federation.deliverer_timeout,
        proxy_url: instance.federation.proxy_url.clone(),
        onion_proxy_url: instance.federation.onion_proxy_url.clone(),
        i2p_proxy_url: instance.federation.i2p_proxy_url.clone(),
        no_proxy: instance.federation.no_proxy.clone(),
        signer: maybe_signer,
        rfc9421_enabled: false,
    }
}

// This builder is used for fetching data.
// The deliverer uses `Sender::from_account`.
pub fn build_federation_agent(
    instance: &Instance,
    maybe_user: Option<&UserAccountDetailed>,
) -> FederationAgent {
    let (signer_key, signer_key_id) = if let Some(user) = maybe_user {
        let actor_key = user.rsa_secret_key.clone();
        let authority = Authority::from(instance);
        let actor_id = local_actor_id_canonical(
            authority.root(),
            user.profile.id,
            &user.profile.username,
        ).to_string();
        let actor_key_id = local_actor_key_id(&actor_id, PublicKeyType::RsaPkcs1);
        (actor_key, actor_key_id)
    } else {
        // TODO: there is no instance actor if authority is key
        let instance_actor_id = local_instance_actor_id(instance.uri_str());
        let instance_actor_key_id = local_actor_key_id(
            &instance_actor_id,
            PublicKeyType::RsaPkcs1,
        );
        let instance_actor_key = instance.rsa_secret_key.clone();
        (instance_actor_key, instance_actor_key_id)
    };
    #[cfg(feature = "mini")]
    let instance_no_signer = {
        let mut instance = instance.clone();
        instance.federation.enabled = false;
        instance
    };
    #[cfg(feature = "mini")]
    let instance = if maybe_user.is_some() {
        instance
    } else {
        &instance_no_signer
    };
    build_federation_agent_with_key(instance, signer_key, signer_key_id)
}

#[cfg(test)]
mod tests {
    use apx_core::crypto::common::SecretKey;
    use super::*;

    #[test]
    fn test_build_federation_agent_private() {
        let instance_uri = "https://social.example";
        let instance = Instance::for_test(instance_uri);
        let agent = build_federation_agent(&instance, None);
        assert_eq!(agent.user_agent.is_none(), true);
        assert_eq!(agent.ssrf_protection_enabled, true);
        assert_eq!(agent.response_size_limit, RESPONSE_SIZE_LIMIT);
        assert_eq!(agent.signer.is_none(), true);
    }

    #[test]
    fn test_build_federation_agent() {
        let instance_uri = "https://social.example";
        let mut instance = Instance::for_test(instance_uri);
        instance.user_agent = Some("Mozilla/5.0".to_owned());
        instance.federation.enabled = true;
        let agent = build_federation_agent(&instance, None);
        assert_eq!(agent.user_agent.unwrap(), "Mozilla/5.0");
        assert_eq!(agent.ssrf_protection_enabled, true);
        assert_eq!(agent.response_size_limit, RESPONSE_SIZE_LIMIT);
        let request_signer = agent.signer.unwrap();
        let SecretKey::Rsa(secret_key) = request_signer.key else {
            panic!("unexpected key type");
        };
        assert_eq!(secret_key, instance.rsa_secret_key);
        assert_eq!(request_signer.key_id, "https://social.example/actor#main-key");
    }

    #[test]
    fn test_build_federation_agent_for_account() {
        let instance_uri = "https://social.example";
        let mut instance = Instance::for_test(instance_uri);
        instance.federation.enabled = true;
        let account = UserAccountDetailed::default();
        let agent = build_federation_agent(&instance, Some(&account));
        let request_signer = agent.signer.unwrap();
        let SecretKey::Rsa(secret_key) = request_signer.key else {
            panic!("unexpected key type");
        };
        assert_eq!(secret_key, account.rsa_secret_key);
        assert_eq!(request_signer.key_id, "https://social.example/users/test#main-key");
    }
}
