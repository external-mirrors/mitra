//! # Public keys and secret keys

use spki::{
    Document,
    SubjectPublicKeyInfoRef,
};
use thiserror::Error;

use crate::{
    crypto::{
        eddsa::{
            ed25519_public_key_from_bytes,
            ed25519_public_key_from_pkcs8_pem,
            ed25519_public_key_from_secret_key,
            ed25519_public_key_to_multikey,
            ed25519_public_key_to_pkcs8_pem,
            Ed25519PublicKey,
            Ed25519SecretKey,
            Ed25519SerializationError,
            EDDSA_ALGORITHM_ID,
        },
        ml_dsa::{
            mldsa44_public_key_from_bytes,
            mldsa44_public_key_from_pkcs8_pem,
            mldsa44_public_key_to_multikey,
            mldsa44_public_key_to_pkcs8_pem,
            MlDsa44PublicKey,
            MlDsaSerializationError,
            ML_DSA_44_ALGORITHM_ID,
        },
        rsa::{
            deserialize_rsa_public_key,
            rsa_public_key_from_pkcs1_der,
            rsa_public_key_to_multikey,
            rsa_public_key_to_pkcs8_pem,
            RsaPublicKey,
            RsaSecretKey,
            RsaSerializationError,
        },
    },
    multibase::Multibase,
    multicodec::Multicodec,
};

/// Errors that may occur during key serialization
#[derive(Debug, Error)]
pub enum KeySerializationError {
    #[error(transparent)]
    Ed25519(#[from] Ed25519SerializationError),

    #[error(transparent)]
    Rsa(#[from] RsaSerializationError),

    #[error(transparent)]
    MlDsa(#[from] MlDsaSerializationError),

    #[error("{0}")]
    Multikey(&'static str),

    #[error("{0}")]
    Pem(&'static str)
}

/// Public key
#[derive(Debug, PartialEq)]
pub enum PublicKey {
    Ed25519(Ed25519PublicKey),
    Rsa(RsaPublicKey),
    MlDsa44(MlDsa44PublicKey),
}

impl PublicKey {
    /// Parses multikey string
    pub fn from_multikey(public_key_multibase: &str) -> Result<Self, KeySerializationError> {
        let (_, public_key_multicode) = Multibase::decode(public_key_multibase)
            .map_err(|_| KeySerializationError::Multikey("invalid key encoding"))?;
        let public_key_decoded = Multicodec::decode(&public_key_multicode)
            .map_err(|_| KeySerializationError::Multikey("unexpected key type"))?;
        let public_key = match public_key_decoded {
            (Multicodec::RsaPub, public_key_der) => {
                let public_key = rsa_public_key_from_pkcs1_der(&public_key_der)?;
                PublicKey::Rsa(public_key)
            },
            (Multicodec::Ed25519Pub, public_key_bytes) => {
                // Validate Ed25519 key
                let public_key = ed25519_public_key_from_bytes(&public_key_bytes)?;
                PublicKey::Ed25519(public_key)
            },
            (Multicodec::MlDsa44Pub, public_key_bytes) => {
                let public_key = mldsa44_public_key_from_bytes(&public_key_bytes)?;
                PublicKey::MlDsa44(public_key)
            },
            _ => return Err(KeySerializationError::Multikey("unexpected key type")),
        };
        Ok(public_key)
    }

    /// Encodes public key into multikey string
    pub fn to_multikey(&self) -> Result<String, KeySerializationError> {
        let multikey = match self {
            Self::Ed25519(ed25519_key) =>
                ed25519_public_key_to_multikey(ed25519_key),
            Self::Rsa(rsa_key) =>
                rsa_public_key_to_multikey(rsa_key)?,
            Self::MlDsa44(public_key) =>
                mldsa44_public_key_to_multikey(public_key),
        };
        Ok(multikey)
    }

    /// Parses public key in PEM format
    pub fn from_pem(public_key_pem: &str) -> Result<Self, KeySerializationError> {
        if let Ok(public_key) = deserialize_rsa_public_key(public_key_pem) {
            return Ok(PublicKey::Rsa(public_key));
        };
        let (_, document) = Document::from_pem(public_key_pem)
            .map_err(|_| KeySerializationError::Pem("invalid PEM data"))?;
        let algorithm_id = SubjectPublicKeyInfoRef::try_from(document.as_bytes())
            .map_err(|_| KeySerializationError::Pem("invalid PEM data"))?
            .algorithm
            .oid;
        let public_key = match algorithm_id {
            EDDSA_ALGORITHM_ID => {
                let public_key = ed25519_public_key_from_pkcs8_pem(public_key_pem)?;
                PublicKey::Ed25519(public_key)
            },
            ML_DSA_44_ALGORITHM_ID => {
                let public_key = mldsa44_public_key_from_pkcs8_pem(public_key_pem)?;
                PublicKey::MlDsa44(public_key)
            },
            _ => return Err(KeySerializationError::Pem("unexpected key type")),
        };
        Ok(public_key)
    }

    /// Encodes public key into PEM format
    pub fn to_pem(&self) -> Result<String, KeySerializationError> {
        let key_pem = match self {
            Self::Ed25519(ed25519_key) =>
                ed25519_public_key_to_pkcs8_pem(*ed25519_key)?,
            Self::Rsa(rsa_key) =>
                rsa_public_key_to_pkcs8_pem(rsa_key)?,
            Self::MlDsa44(public_key) =>
                mldsa44_public_key_to_pkcs8_pem(public_key)?,
        };
        Ok(key_pem)
    }
}

/// Secret key
pub enum SecretKey {
    Ed25519(Ed25519SecretKey),
    Rsa(RsaSecretKey),
}

impl SecretKey {
    /// Returns the public key corresponding to this secret key
    pub fn public_key(&self) -> PublicKey {
        match self {
            Self::Ed25519(secret_key) => {
                let public_key =
                    ed25519_public_key_from_secret_key(secret_key);
                PublicKey::Ed25519(public_key)
            },
            Self::Rsa(rsa_secret_key) => {
                let public_key = RsaPublicKey::from(rsa_secret_key);
                PublicKey::Rsa(public_key)
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use rsa::pkcs1::{EncodeRsaPublicKey, LineEnding};
    use crate::{
        crypto::{
            eddsa::generate_weak_ed25519_key,
            ml_dsa::{
                generate_mldsa44_key,
                mldsa44_public_key_from_secret_key,
            },
            rsa::generate_weak_rsa_key,
        },
    };
    use super::*;

    #[test]
    fn test_public_key_ed25519_multikey_encode_decode() {
        let secret_key = generate_weak_ed25519_key();
        let public_key = PublicKey::Ed25519(ed25519_public_key_from_secret_key(&secret_key));
        let encoded = public_key.to_multikey().unwrap();
        let decoded = PublicKey::from_multikey(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }

    #[test]
    fn test_public_key_ed25519_multikey_encode_decode_base64() {
        let secret_key = generate_weak_ed25519_key();
        let public_key = ed25519_public_key_from_secret_key(&secret_key);
        let public_key_multicode = Multicodec::Ed25519Pub.encode(public_key.as_bytes());
        let encoded = Multibase::Base64UrlNoPad.encode(&public_key_multicode);
        let decoded = PublicKey::from_multikey(&encoded).unwrap();
        assert_eq!(decoded, PublicKey::Ed25519(public_key));
    }

    #[test]
    fn test_public_key_rsa_multikey_encode_decode() {
        let secret_key = generate_weak_rsa_key().unwrap();
        let public_key = PublicKey::Rsa(RsaPublicKey::from(secret_key));
        let encoded = public_key.to_multikey().unwrap();
        let decoded = PublicKey::from_multikey(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }

    #[test]
    fn test_public_key_ed25519_pem_encode_decode() {
        let secret_key = generate_weak_ed25519_key();
        let public_key = PublicKey::Ed25519(ed25519_public_key_from_secret_key(&secret_key));
        let encoded = public_key.to_pem().unwrap();
        let decoded = PublicKey::from_pem(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }

    #[test]
    fn test_public_key_rsa_pem_encode_decode() {
        let secret_key = generate_weak_rsa_key().unwrap();
        let public_key = PublicKey::Rsa(RsaPublicKey::from(secret_key));
        let encoded = public_key.to_pem().unwrap();
        let decoded = PublicKey::from_pem(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }

    #[test]
    fn test_public_key_rsa_pem_decode_pkcs1() {
        let secret_key = generate_weak_rsa_key().unwrap();
        let public_key = RsaPublicKey::from(secret_key);
        let encoded = public_key.to_pkcs1_pem(LineEnding::LF).unwrap();
        let decoded = PublicKey::from_pem(&encoded).unwrap();
        assert_eq!(decoded, PublicKey::Rsa(public_key));
    }

    #[test]
    fn test_public_key_rsa_pem_decode_nowrap() {
        let public_key_pem = "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQC8ehqQ7n6+pw19U8q2UtxE/9017STW3yRnnqV5nVk8LJ00ba+berqwekxDW+nw77GAu3TJ+hYeeSerUNPup7y3yO3V
YsFtrgWDQ/s8k86sNBU+Ce2GOL7seh46kyAWgJeohh4Rcrr23rftHbvxOcRM8VzYuCeb1DgVhPGtA0xULwIDAQAB\n-----END PUBLIC KEY-----";
        let decoded = PublicKey::from_pem(public_key_pem).unwrap();
        assert!(matches!(decoded, PublicKey::Rsa(_)));
    }

    #[test]
    fn test_public_key_mldsa44_multikey_encode_decode() {
        let secret_key = generate_mldsa44_key();
        let public_key = mldsa44_public_key_from_secret_key(&secret_key);
        let public_key = PublicKey::MlDsa44(public_key);
        let encoded = public_key.to_multikey().unwrap();
        let decoded = PublicKey::from_multikey(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }

    #[test]
    fn test_public_key_mldsa44_pem_encode_decode() {
        let secret_key = generate_mldsa44_key();
        let public_key = mldsa44_public_key_from_secret_key(&secret_key);
        let public_key = PublicKey::MlDsa44(public_key);
        let encoded = public_key.to_pem().unwrap();
        let decoded = PublicKey::from_pem(&encoded).unwrap();
        assert_eq!(decoded, public_key);
    }
}
