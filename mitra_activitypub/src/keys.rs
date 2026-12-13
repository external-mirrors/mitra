use apx_core::{
    crypto::{
        common::{
            KeySerializationError,
            PublicKey,
        },
        eddsa::{
            ed25519_public_key_from_secret_key,
            Ed25519SecretKey,
        },
        ml_dsa::mldsa44_public_key_to_bytes,
        rsa::{
            rsa_public_key_to_pkcs1_der,
            RsaPublicKey,
            RsaSecretKey,
        },
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue};

use mitra_models::profiles::types::{DbActorKey, PublicKeyType};
use mitra_validators::{
    errors::ValidationError,
};

use crate::{
    identifiers::{canonicalize_id, local_actor_key_id},
    vocabulary::MULTIKEY,
};

fn into_validation_error(key_error: KeySerializationError) -> ValidationError {
    match key_error {
        KeySerializationError::Rsa(_) => ValidationError("invalid RSA key"),
        KeySerializationError::Ed25519(_) => ValidationError("invalid Ed25519 key"),
        KeySerializationError::MlDsa(_) => ValidationError("invalid ML-DSA key"),
        KeySerializationError::Multikey(message) => ValidationError(message),
        KeySerializationError::Pem(message) => ValidationError(message),
    }
}

fn to_db_key(key_id: &str, public_key: PublicKey) -> Result<DbActorKey, ValidationError> {
    let key_id = canonicalize_id(key_id)?;
    let (key_type, key_data) = match public_key {
        PublicKey::Rsa(public_key) => {
            let public_key_der = rsa_public_key_to_pkcs1_der(&public_key)
                .map_err(|error| into_validation_error(error.into()))?;
            (PublicKeyType::RsaPkcs1, public_key_der)
        },
        PublicKey::Ed25519(public_key) => {
            (PublicKeyType::Ed25519, public_key.to_bytes().to_vec())
        },
        PublicKey::MlDsa44(public_key) => {
            let public_key_bytes = mldsa44_public_key_to_bytes(&public_key);
            (PublicKeyType::MlDsa44, public_key_bytes.to_vec())
        },
    };
    let db_key = DbActorKey {
        id: key_id.to_string(),
        key_type,
        key_data,
    };
    Ok(db_key)
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(test, derive(Default))]
#[serde(rename_all = "camelCase")]
pub struct PublicKeyPem {
    pub id: String,
    pub owner: String,
    pub public_key_pem: String,
}

impl PublicKeyPem {
    pub fn new(
        key_id: String,
        owner_id: String,
        public_key: PublicKey,
    ) -> Result<Self, KeySerializationError> {
        let public_key_pem = Self {
            id: key_id,
            owner: owner_id,
            public_key_pem: public_key.to_pem()?,
        };
        Ok(public_key_pem)
    }

    pub fn new_local(
        actor_id: &str,
        secret_key: &RsaSecretKey,
    ) -> Result<Self, KeySerializationError> {
        let public_key = RsaPublicKey::from(secret_key);
        let key_id = local_actor_key_id(actor_id, PublicKeyType::RsaPkcs1);
        Self::new(key_id, actor_id.to_owned(), PublicKey::Rsa(public_key))
    }

    pub fn public_key(&self) -> Result<PublicKey, ValidationError> {
        let public_key = PublicKey::from_pem(&self.public_key_pem)
            .map_err(into_validation_error)?;
        Ok(public_key)
    }

    pub fn to_db_key(&self) -> Result<DbActorKey, ValidationError> {
        to_db_key(&self.id, self.public_key()?)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Multikey {
    pub id: String,
    #[serde(rename = "type")]
    pub object_type: String,
    pub controller: String,
    pub public_key_multibase: String,
}

// FEP-521a
impl Multikey {
    pub fn new(
        key_id: String,
        owner_id: String,
        public_key: PublicKey,
    ) -> Result<Self, KeySerializationError> {
        let multikey = Self {
            id: key_id,
            object_type: MULTIKEY.to_owned(),
            controller: owner_id,
            public_key_multibase: public_key.to_multikey()?,
        };
        Ok(multikey)
    }

    pub fn new_ed25519_local(
        actor_id: &str,
        secret_key: &Ed25519SecretKey,
    ) -> Result<Self, KeySerializationError> {
        let public_key = ed25519_public_key_from_secret_key(secret_key);
        let key_id = local_actor_key_id(actor_id, PublicKeyType::Ed25519);
        Self::new(key_id, actor_id.to_owned(), PublicKey::Ed25519(public_key))
    }

    pub fn new_rsa_local(
        actor_id: &str,
        secret_key: &RsaSecretKey,
    ) -> Result<Self, KeySerializationError> {
        let public_key = RsaPublicKey::from(secret_key);
        let key_id = local_actor_key_id(actor_id, PublicKeyType::RsaPkcs1);
        Self::new(key_id, actor_id.to_owned(), PublicKey::Rsa(public_key))
    }

    pub fn public_key(&self) -> Result<PublicKey, ValidationError> {
        let public_key = PublicKey::from_multikey(&self.public_key_multibase)
            .map_err(into_validation_error)?;
        Ok(public_key)
    }

    pub fn to_db_key(&self) -> Result<DbActorKey, ValidationError> {
        to_db_key(&self.id, self.public_key()?)
    }
}

pub fn verification_method_to_public_key(
    verification_method: JsonValue,
) -> Result<PublicKey, ValidationError> {
    if verification_method["type"].as_str() == Some(MULTIKEY) {
        let key: Multikey = serde_json::from_value(verification_method)
            .map_err(|_| ValidationError("invalid verification method"))?;
        key.public_key()
    } else {
        let key: PublicKeyPem = serde_json::from_value(verification_method)
            .map_err(|_| ValidationError("invalid verification method"))?;
        key.public_key()
    }
}

#[cfg(test)]
mod tests {
    use apx_core::{
        crypto::{
            eddsa::{
                ed25519_public_key_from_bytes,
                generate_ed25519_key,
            },
            rsa::{
                generate_weak_rsa_key,
                rsa_public_key_from_pkcs1_der,
            },
        },
    };
    use super::*;

    #[test]
    fn test_public_key_pem() {
        let actor_id = "https://test.example/users/1";
        let secret_key = generate_weak_rsa_key().unwrap();
        let public_key_pem = PublicKeyPem::new_local(actor_id, &secret_key).unwrap();
        assert_eq!(public_key_pem.id, "https://test.example/users/1#main-key");
        assert_eq!(public_key_pem.owner, actor_id);
        let db_key = public_key_pem.to_db_key().unwrap();
        assert_eq!(db_key.id, public_key_pem.id);
        assert_eq!(db_key.key_type, PublicKeyType::RsaPkcs1);
        let public_key = rsa_public_key_from_pkcs1_der(&db_key.key_data).unwrap();
        assert_eq!(public_key, RsaPublicKey::from(secret_key));
    }

    #[test]
    fn test_multikey_ed25519() {
        let actor_id = "https://test.example/users/1";
        let secret_key = generate_ed25519_key();
        let multikey = Multikey::new_ed25519_local(actor_id, &secret_key).unwrap();
        assert_eq!(multikey.id, "https://test.example/users/1#ed25519-key");
        assert_eq!(multikey.controller, actor_id);
        let db_key = multikey.to_db_key().unwrap();
        assert_eq!(db_key.id, multikey.id);
        assert_eq!(db_key.key_type, PublicKeyType::Ed25519);
        let public_key = ed25519_public_key_from_bytes(&db_key.key_data).unwrap();
        assert_eq!(public_key, ed25519_public_key_from_secret_key(&secret_key));
    }
}
