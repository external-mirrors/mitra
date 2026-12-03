//! ML-DSA utilities
use ml_dsa::{
    pkcs8::{
        spki::{
            der::pem::LineEnding,
            AssociatedAlgorithmIdentifier,
            Error as Pkcs8Error,
        },
        DecodePublicKey,
        EncodePublicKey,
        ObjectIdentifier,
    },
    MlDsa44,
    EncodedSignature,
    EncodedVerifyingKey,
    Error as MlDsaError,
    Generate,
    Keypair as _,
    Signature,
    SigningKey,
    Signer,
    Verifier,
    VerifyingKey,
};
use thiserror::Error;

use crate::{
    multibase::Multibase,
    multicodec::Multicodec,
};

const ML_DSA_44_KEY_SIZE: usize = 1312;
const ML_DSA_44_SIGNATURE_SIZE: usize = 2420;

pub(crate) const ML_DSA_44_ALGORITHM_ID: ObjectIdentifier =
    MlDsa44::ALGORITHM_IDENTIFIER.oid;

/// ML-DSA-44 secret key
pub type MlDsa44SecretKey = SigningKey::<MlDsa44>;
/// ML-DSA-44 public key
pub type MlDsa44PublicKey = VerifyingKey::<MlDsa44>;

/// Errors that may occur during ML-DSA key (de)serialization
#[derive(Debug, Error)]
pub enum MlDsaSerializationError {
    #[error("invalid encoding")]
    InvalidEncoding,

    #[error(transparent)]
    Pkcs8Error(#[from] Pkcs8Error),
}

/// Generates ML-DSA-44 secret key
pub fn generate_mldsa44_key() -> MlDsa44SecretKey {
    let secret_key = MlDsa44SecretKey::generate();
    secret_key
}

#[allow(dead_code)]
/// Produces a public key from the ML-DSA-44 secret key
pub(crate) fn mldsa44_public_key_from_secret_key(
    secret_key: &MlDsa44SecretKey,
) -> MlDsa44PublicKey {
    secret_key.verifying_key()
}

/// Converts ML-DSA-44 public keys to byte array
pub fn mldsa44_public_key_to_bytes(
    public_key: &MlDsa44PublicKey,
) -> [u8; ML_DSA_44_KEY_SIZE] {
    *public_key.encode().as_ref()
}

/// Parses ML-DSA-44 public key from byte array
pub fn mldsa44_public_key_from_bytes(
    bytes: &[u8],
) -> Result<MlDsa44PublicKey, MlDsaSerializationError> {
    let encoded_key = EncodedVerifyingKey::<MlDsa44>::try_from(bytes)
        .map_err(|_| MlDsaSerializationError::InvalidEncoding)?;
    let public_key = VerifyingKey::decode(&encoded_key);
    Ok(public_key)
}

/// Serializes ML-DSA-44 public key in multikey format
pub(crate) fn mldsa44_public_key_to_multikey(
    public_key: &MlDsa44PublicKey,
) -> String {
    let public_key_bytes = mldsa44_public_key_to_bytes(public_key);
    let public_key_multicode =
        Multicodec::MlDsa44Pub.encode(&public_key_bytes);
    Multibase::Base58Btc.encode(&public_key_multicode)
}

/// Serializes ML-DSA-44 public key in PKCS8 PEM format
pub(crate) fn mldsa44_public_key_to_pkcs8_pem(
    public_key: &MlDsa44PublicKey,
) -> Result<String, MlDsaSerializationError> {
    // LF = \n
    let public_key_pem = public_key.to_public_key_pem(LineEnding::LF)?;
    Ok(public_key_pem)
}

/// Decodes ML-DSA-44 public key from PKCS8 PEM format
pub(crate) fn mldsa44_public_key_from_pkcs8_pem(
    public_key_pem: &str,
) -> Result<MlDsa44PublicKey, MlDsaSerializationError> {
    let public_key = MlDsa44PublicKey::from_public_key_pem(public_key_pem)?;
    Ok(public_key)
}

/// Errors that may occur during ML-DSA signature verification
#[derive(Debug, Error)]
pub enum MlDsaSignatureError {
    #[error("invalid signature encoding")]
    InvalidEncoding,

    #[error(transparent)]
    InvalidSignature(#[from] MlDsaError),
}

/// Creates ML-DSA-44 signature
pub fn create_mldsa44_signature(
    secret_key: &MlDsa44SecretKey,
    message: &[u8],
) -> [u8; ML_DSA_44_SIGNATURE_SIZE] {
    let signature = secret_key.sign(message);
    *signature.encode().as_ref()
}

/// Verifies ML-DSA-44 signature
pub fn verify_mldsa44_signature(
    public_key: &MlDsa44PublicKey,
    message: &[u8],
    signature: &[u8],
) -> Result<(), MlDsaSignatureError> {
    let encoded_signature = EncodedSignature::<MlDsa44>::try_from(signature)
        .map_err(|_| MlDsaSignatureError::InvalidEncoding)?;
    let signature = Signature::decode(&encoded_signature)
        .ok_or(MlDsaSignatureError::InvalidEncoding)?;
    public_key.verify(message, &signature)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mldsa44_public_key_to_from_bytes() {
        let secret_key = generate_mldsa44_key();
        let public_key = secret_key.verifying_key();
        let bytes = mldsa44_public_key_to_bytes(&public_key);
        let from_bytes = mldsa44_public_key_from_bytes(&bytes).unwrap();
        assert_eq!(from_bytes, public_key);
    }

    #[test]
    fn test_verify_mldsa44_signature() {
        let secret_key = generate_mldsa44_key();
        let message = "test";
        let signature = create_mldsa44_signature(
            &secret_key,
            message.as_bytes(),
        );
        let public_key = mldsa44_public_key_from_secret_key(&secret_key);
        let result = verify_mldsa44_signature(
            &public_key,
            message.as_bytes(),
            &signature,
        );
        assert_eq!(result.is_ok(), true);
    }
}
